use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: OsString,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Read/enumerate/allocate, file-type queries, sort, in milliseconds.
#[derive(Debug, Default)]
pub struct DirectoryProfile(pub f64, pub f64, pub f64);

/// Read only the requested directory, without filtering or following symlinks.
/// This blocking filesystem operation belongs on the caller's background executor.
pub fn list_dir(path: impl AsRef<Path>) -> io::Result<Vec<DirectoryEntry>> {
    read_directory(path.as_ref(), false).map(|(entries, _)| entries)
}

pub fn list_dir_profiled(
    path: impl AsRef<Path>,
) -> io::Result<(Vec<DirectoryEntry>, DirectoryProfile)> {
    read_directory(path.as_ref(), true)
}
fn read_directory(
    path: &Path,
    profile: bool,
) -> io::Result<(Vec<DirectoryEntry>, DirectoryProfile)> {
    let started = profile.then(Instant::now);
    let mut types = Duration::ZERO;
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let type_started = profile.then(Instant::now);
        let is_dir = entry.file_type()?.is_dir();
        if let Some(started) = type_started {
            types += started.elapsed();
        }
        entries.push(DirectoryEntry {
            name: entry.file_name(),
            path: entry.path(),
            is_dir,
        });
    }
    let read = started.map(|s| s.elapsed().saturating_sub(types));
    let sorting = profile.then(Instant::now);
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.;
    Ok((
        entries,
        DirectoryProfile(
            read.map_or(0., ms),
            ms(types),
            sorting.map_or(0., |s| ms(s.elapsed())),
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiled_listing_preserves_entries_and_sort_order() {
        let root =
            std::env::temp_dir().join(format!("tempest-directory-profile-{}", std::process::id()));
        fs::create_dir_all(root.join("z-dir")).unwrap();
        fs::write(root.join("a-file"), b"a").unwrap();
        let plain = list_dir(&root).unwrap();
        let (profiled, phases) = list_dir_profiled(&root).unwrap();
        assert_eq!(profiled, plain);
        assert_eq!(profiled[0].name, "z-dir");
        assert!(phases.0 >= 0. && phases.1 >= 0. && phases.2 >= 0.);
        fs::remove_dir_all(root).unwrap();
    }
}
