//! First-launch copies of the two per-user data roots.

use std::{
    fs::{self, DirBuilder, File, FileTimes, Metadata, OpenOptions, Permissions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

const LEGACY_SUPPORT: &str = "Library/Application Support/Tempest";
const SUPPORT: &str = "Library/Application Support/Fogbow";
const LEGACY_CACHES: &str = "Library/Caches/Tempest";
const LEGACY_LOWERCASE_CACHES: &str = "Library/Caches/tempest";
const CACHES: &str = "Library/Caches/Fogbow";
const MARKER: &str = ".migration.json";

#[derive(Debug)]
pub enum Outcome {
    Fresh,
    AlreadyPresent,
    Migrated(Report),
    Failed(io::Error),
}

#[derive(Debug, Default)]
pub struct Report {
    pub entries: u64,
    pub bytes: u64,
    pub skipped: Vec<(PathBuf, String)>,
    pub changed_during_copy: Vec<PathBuf>,
    pub rekeyed: usize,
    pub set_aside: Option<String>,
    pub elapsed: Duration,
}

pub fn support_root(home: &Path) -> PathBuf {
    home.join(SUPPORT)
}

pub fn legacy_support_root(home: &Path) -> PathBuf {
    home.join(LEGACY_SUPPORT)
}

pub fn caches(home: &Path) -> PathBuf {
    home.join(CACHES)
}

/// Migrate both independent roots before returning the path to use for stores.
pub fn app_support(home: &Path) -> (PathBuf, [Outcome; 2]) {
    let support = support_root(home);
    let outcomes = [
        migrate_root(&legacy_support_root(home), &support),
        migrate_caches(home, &support).unwrap_or_else(Outcome::Failed),
    ];
    (support, outcomes)
}

fn migrate_caches(home: &Path, support: &Path) -> io::Result<Outcome> {
    let upper = home.join(LEGACY_CACHES);
    let lower = home.join(LEGACY_LOWERCASE_CACHES);
    let new = caches(home);
    let alternate = Paths::new(&lower, &new, support)?;
    if !present(&upper)?
        || alternate
            .marker()?
            .is_some_and(|marker| alternate.has_skips(&marker))
    {
        alternate.run(&Filesystem)
    } else {
        Paths::new(&upper, &new, support)?.run(&Filesystem)
    }
}

pub fn migrate_root(old: &Path, new: &Path) -> Outcome {
    migrate_root_with(old, new, &Filesystem)
}

pub struct Session {
    _exclusive: File,
    _live: File,
}

/// Protect the data roots until this app session exits, even when the first
/// running process owns the exclusive lock and we join it.
pub fn hold_session(support: &Path) -> io::Result<Session> {
    let old = support.with_file_name("Tempest");
    let paths = Paths::new(&old, support, support)?;
    paths.check_separate(old.canonicalize().ok().as_deref())?;
    fs::create_dir_all(paths.parent)?;
    let [exclusive, live] = open_session_locks(&paths.session)?;
    live.lock_shared()?;
    match exclusive.try_lock() {
        Ok(()) | Err(fs::TryLockError::WouldBlock) => {}
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    Ok(Session {
        _exclusive: exclusive,
        _live: live,
    })
}

fn session_paths(root: &Path) -> [PathBuf; 2] {
    let name = root
        .file_name()
        .expect("validated migration root name")
        .to_string_lossy();
    [
        root.with_file_name(format!(".{name}.session.lock")),
        root.with_file_name(format!(".{name}.sessions.lock")),
    ]
}

fn open_session_locks(paths: &[PathBuf; 2]) -> io::Result<[File; 2]> {
    let open = |path: &Path| {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(io::Error::other("Invalid session lock"));
        }
        Ok(file)
    };
    Ok([open(&paths[0])?, open(&paths[1])?])
}

fn lock_for_migration(file: &File) -> io::Result<()> {
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => io::Error::new(
            ErrorKind::WouldBlock,
            "Another Fogbow session is using the data roots",
        ),
        fs::TryLockError::Error(error) => error,
    })
}

trait Ops {
    fn copy(&self, source: &mut File, destination: &Path) -> Result<CopyKind, CopyError>;

    fn sync(&self, file: &File, _: &Path) -> io::Result<()> {
        file.sync_all()
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn publish(&self, staging: &Path, new: &Path) -> io::Result<()> {
        rename_exclusive(staging, new)
    }
}

struct Filesystem;

impl Ops for Filesystem {
    fn copy(&self, source: &mut File, destination: &Path) -> Result<CopyKind, CopyError> {
        #[cfg(target_os = "macos")]
        {
            use std::{os::fd::AsRawFd, os::unix::ffi::OsStrExt};

            let path = std::ffi::CString::new(destination.as_os_str().as_bytes())
                .map_err(io::Error::from)?;
            // The open source descriptor pins the file we probed. APFS can clone
            // its data without reopening the source path or following a new link.
            // SAFETY: the descriptor and C string are live for this call.
            if unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, path.as_ptr(), 0) }
                == 0
            {
                return Ok(CopyKind::Clone);
            }
        }
        copy_bytes(source, destination)
    }
}

enum CopyKind {
    Clone,
    Stream,
}

#[derive(Debug)]
enum CopyError {
    Source(io::Error),
    Destination(io::Error),
}

impl From<io::Error> for CopyError {
    fn from(error: io::Error) -> Self {
        Self::Destination(error)
    }
}

impl From<CopyError> for io::Error {
    fn from(error: CopyError) -> Self {
        match error {
            CopyError::Source(error) | CopyError::Destination(error) => error,
        }
    }
}

fn copy_bytes(source: &mut impl Read, destination: &Path) -> Result<CopyKind, CopyError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        match source.read(&mut buffer) {
            Ok(0) => return Ok(CopyKind::Stream),
            Ok(read) => file.write_all(&buffer[..read])?,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(CopyError::Source(error)),
        }
    }
}

struct Paths<'a> {
    old: &'a Path,
    new: &'a Path,
    parent: &'a Path,
    name: std::borrow::Cow<'a, str>,
    lock: PathBuf,
    staging: PathBuf,
    pending: PathBuf,
    session: [PathBuf; 2],
}

impl<'a> Paths<'a> {
    fn new(old: &'a Path, new: &'a Path, session_root: &Path) -> io::Result<Self> {
        let name = new
            .file_name()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Migration root has no name"))?
            .to_string_lossy();
        let parent = new
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Ok(Self {
            old,
            new,
            parent,
            lock: parent.join(format!(".{name}.migrating.lock")),
            staging: parent.join(format!(".{name}.migrating")),
            pending: parent.join(format!(".{name}.migration-pending.json")),
            session: session_paths(session_root),
            name,
        })
    }

    fn run(&self, ops: &dyn Ops) -> io::Result<Outcome> {
        if !present(&self.pending)?
            && let Some(marker) = self.marker()?
            && !self.has_skips(&marker)
        {
            return Ok(Outcome::AlreadyPresent);
        }

        // A user can symlink the old root elsewhere. Check that none of the
        // sibling paths we may write can be inside that root before taking a lock.
        self.check_separate(old_directory(self.old)?.as_deref())?;
        fs::create_dir_all(self.parent)?;
        let lock = lock_current(&self.lock)?;
        let result = self.run_locked(ops);
        let cleanup = remove_file(&self.lock);
        drop(lock);
        match result {
            Ok(outcome) => {
                cleanup?;
                Ok(outcome)
            }
            Err(error) => Err(error),
        }
    }

    fn check_separate(&self, old: Option<&Path>) -> io::Result<()> {
        if let Some(old) = old {
            let parent = resolve_existing(self.parent);
            let protected = [
                self.new,
                &self.staging,
                &self.lock,
                &self.pending,
                &self.session[0],
                &self.session[1],
            ];
            if parent.starts_with(old)
                || resolve_existing(self.session[0].parent().expect("session parent"))
                    .starts_with(old)
                || protected
                    .into_iter()
                    .any(|path| path.canonicalize().is_ok_and(|path| old.starts_with(path)))
                || traverses(self.old, &protected)?
            {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "Migration source overlaps a destination",
                ));
            }
        }
        Ok(())
    }

    fn run_locked(&self, ops: &dyn Ops) -> io::Result<Outcome> {
        let pending = present(&self.pending)?;
        let new_exists = present(self.new)?;
        let marker = self.marker()?;
        if !pending
            && marker
                .as_ref()
                .is_some_and(|marker| !self.has_skips(marker))
        {
            return Ok(Outcome::AlreadyPresent);
        }
        let old = old_directory(self.old)?;
        self.check_separate(old.as_deref())?;
        let [exclusive, live] = open_session_locks(&self.session)?;
        lock_for_migration(&live)?;
        lock_for_migration(&exclusive)?;
        if let Some(mut marker) = marker {
            if self.has_skips(&marker)
                && let Some(old) = old.as_deref()
            {
                self.top_up(old, ops, &mut marker)?;
            }
            if pending {
                self.finish_publication(ops)?;
            }
            return Ok(Outcome::AlreadyPresent);
        }
        let Some(old) = old else {
            if !new_exists {
                create_private_dir(self.new)?;
            }
            if !fs::symlink_metadata(self.new)?.is_dir() {
                return Err(io::Error::other("Migration destination is not a directory"));
            }
            self.write_marker(self.new, None, ops, &Report::default(), &[], &[])?;
            self.sync_directory(self.new, ops)?;
            self.finish_publication(ops)?;
            return Ok(if new_exists {
                Outcome::AlreadyPresent
            } else {
                Outcome::Fresh
            });
        };
        let mut set_asides = if pending {
            self.read_set_asides()?
        } else {
            Vec::new()
        };
        self.write_pending(ops, &set_asides, None)?;

        let mut report = Report::default();
        let result = self.copy_and_publish(&old, new_exists, ops, &mut report, &mut set_asides);
        if let Err(error) = result {
            let _ = remove_staging(&self.staging);
            // The synced "copying" record already makes the failure retryable,
            // even if there is no space to update it with the error.
            let _ = self.write_pending(ops, &set_asides, Some(&error));
            return Err(error);
        }
        self.finish_publication(ops)?;
        report.set_aside = set_asides.into_iter().next();
        Ok(Outcome::Migrated(report))
    }

    fn sync_directory(&self, path: &Path, ops: &dyn Ops) -> io::Result<()> {
        ops.sync(&File::open(path)?, path)
    }

    fn finish_publication(&self, ops: &dyn Ops) -> io::Result<()> {
        self.sync_directory(self.parent, ops)?;
        if present(&self.pending)? {
            remove_file(&self.pending)?;
            self.sync_directory(self.parent, ops)?;
        }
        Ok(())
    }

    fn marker(&self) -> io::Result<Option<Value>> {
        if !has_marker(self.new)? {
            return Ok(None);
        }
        let bytes = fs::read(self.new.join(MARKER))?;
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn has_skips(&self, marker: &Value) -> bool {
        marker["source"].as_str() == self.old.to_str()
            && marker["skipped"]
                .as_array()
                .is_some_and(|skips| !skips.is_empty())
    }

    fn top_up(&self, old: &Path, ops: &dyn Ops, marker: &mut Value) -> io::Result<()> {
        let new = self.new.canonicalize()?;
        if new.starts_with(old) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Migration source overlaps a destination",
            ));
        }
        let skips = marker["skipped"]
            .as_array()
            .expect("marker has skipped entries")
            .clone();
        let mut recorded = skips.clone();
        let mut remaining = Vec::new();
        for skip in &skips {
            let Some(relative) = skip["path"].as_str().map(Path::new) else {
                remaining.push(skip.clone());
                continue;
            };
            if !regular_parents(old, relative)? || !regular_parents(&new, relative)? {
                remaining.push(skip.clone());
                continue;
            }
            let target = new.join(relative);
            if present(&target)? {
                remaining.retain(|entry| entry["path"] != skip["path"]);
                continue;
            }
            let stage = tempfile::tempdir_in(self.parent)?;
            let staged = stage.path().join("entry");
            let mut report = Report::default();
            let mut walk = Walk {
                old,
                legacy: None,
                new_final: &new,
                ops,
                report: &mut report,
                directories: Vec::new(),
            };
            walk.entry(&old.join(relative), &staged)?;
            for (path, metadata) in walk.directories.into_iter().rev() {
                ops.sync(&restore_metadata(&path, &metadata)?, &path)?;
            }
            if present(&staged)? {
                // Keep the parent skip until publication is durable. If a
                // retry finds the parent present, it still has the child skips.
                if merge_skips(&mut recorded, skipped_entries(&report)) {
                    self.write_top_up_skips(marker, &recorded, ops)?;
                }
                match rename_exclusive(&staged, &target) {
                    Ok(()) => {
                        self.sync_directory(target.parent().expect("retry target parent"), ops)?;
                        remaining.retain(|entry| entry["path"] != skip["path"]);
                        merge_skips(&mut remaining, skipped_entries(&report));
                    }
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            } else {
                merge_skips(&mut remaining, skipped_entries(&report));
            }
        }
        if remaining != recorded {
            self.write_top_up_skips(marker, &remaining, ops)?;
        }
        Ok(())
    }

    fn write_top_up_skips(
        &self,
        marker: &mut Value,
        skips: &[Value],
        ops: &dyn Ops,
    ) -> io::Result<()> {
        marker["skipped"] = json!(skips);
        write_json(&self.new.join(MARKER), marker)?;
        self.sync_directory(self.new, ops)
    }

    fn read_set_asides(&self) -> io::Result<Vec<String>> {
        let record = fs::symlink_metadata(&self.pending)
            .ok()
            .filter(|metadata| metadata.is_file())
            .and_then(|_| fs::read(&self.pending).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        let names = match record["set_asides"].as_array() {
            Some(names) => names.iter().filter_map(Value::as_str).collect::<Vec<_>>(),
            None => record["set_aside"].as_str().into_iter().collect(),
        };
        let mut set_asides = Vec::new();
        for name in names {
            if self.valid_set_aside(name) && present(&self.parent.join(name))? {
                set_asides.push(name.to_owned());
            }
        }
        Ok(set_asides)
    }

    fn write_pending(
        &self,
        ops: &dyn Ops,
        set_asides: &[String],
        error: Option<&io::Error>,
    ) -> io::Result<()> {
        write_json(
            &self.pending,
            &json!({
                "state": if error.is_some() { "failed" } else { "copying" },
                "source": self.old.to_string_lossy(),
                "time": epoch_seconds(ops.now()),
                "set_aside": set_asides.first(),
                "set_asides": set_asides,
                "error": error.map(ToString::to_string),
            }),
        )?;
        crate::atomic::sync_parent(&self.pending)
    }

    fn copy_and_publish(
        &self,
        old: &Path,
        park_destination: bool,
        ops: &dyn Ops,
        report: &mut Report,
        set_asides: &mut Vec<String>,
    ) -> io::Result<()> {
        let started = Instant::now();
        remove_staging(&self.staging)?;
        create_private_dir(&self.staging)?;
        let new_final = self
            .parent
            .canonicalize()?
            .join(self.new.file_name().expect("validated migration root name"));
        let mut walk = Walk {
            old,
            legacy: None,
            new_final: &new_final,
            ops,
            report,
            directories: Vec::new(),
        };
        walk.directory(old, &self.staging, fs::metadata(old)?)?;
        walk.report.rekeyed = rekey_scratches(&self.staging, old, &new_final, ops)?;
        let parked = if park_destination {
            let mut name = format!(
                "{}.before-migration-{}",
                self.name,
                epoch_seconds(ops.now())
            );
            let base = name.clone();
            let mut number = 2;
            while present(&self.parent.join(&name))? {
                name = format!("{base}-{number}");
                number += 1;
            }
            Some(name)
        } else {
            None
        };
        if let Some(name) = &parked {
            set_asides.insert(0, name.clone());
            let park = self
                .write_pending(ops, set_asides, None)
                .and_then(|()| rename_exclusive(self.new, &self.parent.join(name)));
            if let Err(error) = park {
                set_asides.remove(0);
                return Err(error);
            }
        }
        let result = (|| {
            let mut carried_over = Vec::new();
            for name in set_asides.iter() {
                self.carry_over(name, &mut walk, &mut carried_over)?;
            }
            walk.report.elapsed = started.elapsed();
            self.write_marker(
                &self.staging,
                Some(old),
                ops,
                walk.report,
                &carried_over,
                set_asides,
            )?;
            for (path, metadata) in walk.directories.into_iter().rev() {
                ops.sync(&restore_metadata(&path, &metadata)?, &path)?;
            }
            ops.publish(&self.staging, self.new)
        })();
        if let Err(error) = result {
            if let Some(name) = parked {
                let parked = self.parent.join(&name);
                if let Err(restore) = rename_exclusive(&parked, self.new) {
                    return Err(io::Error::other(format!(
                        "{error}; could not restore the failed session from {}: {restore}",
                        parked.display()
                    )));
                }
                set_asides.remove(0);
            }
            return Err(error);
        }
        report.elapsed = started.elapsed();
        Ok(())
    }

    fn valid_set_aside(&self, name: &str) -> bool {
        Path::new(name).file_name().and_then(|part| part.to_str()) == Some(name)
            && ["before-migration", "after-failed-migration"]
                .iter()
                .any(|kind| name.starts_with(&format!("{}.{kind}-", self.name)))
    }

    fn carry_over(
        &self,
        name: &str,
        migration: &mut Walk<'_>,
        carried_over: &mut Vec<String>,
    ) -> io::Result<()> {
        let parked = self.parent.join(name);
        if !fs::metadata(&parked).is_ok_and(|metadata| metadata.is_dir()) {
            return Ok(());
        }
        let parked = parked.canonicalize()?;
        let staging = self.staging.canonicalize()?;
        if staging.starts_with(&parked) || parked.starts_with(staging) {
            return Ok(());
        }
        let mut report = Report::default();
        let mut walk = Walk {
            old: &parked,
            legacy: Some(migration.old),
            new_final: migration.new_final,
            ops: migration.ops,
            report: &mut report,
            directories: Vec::new(),
        };
        for child in fs::read_dir(&parked)? {
            let child = child?;
            let name = child.file_name();
            let target = self.staging.join(&name);
            if name != MARKER && !present(&target)? {
                walk.entry(&child.path(), &target)?;
                if present(&target)? {
                    carried_over.push(name.to_string_lossy().into_owned());
                }
            }
        }
        migration.directories.extend(walk.directories);
        carried_over.sort();
        Ok(())
    }

    fn write_marker(
        &self,
        root: &Path,
        old: Option<&Path>,
        ops: &dyn Ops,
        report: &Report,
        carried_over: &[String],
        set_asides: &[String],
    ) -> io::Result<()> {
        let changed: Vec<_> = report
            .changed_during_copy
            .iter()
            .map(|path| path.to_string_lossy())
            .collect();
        write_json(
            &root.join(MARKER),
            &json!({
                "source": old.map(|_| self.old.to_string_lossy()),
                "resolved_source": old.map(Path::to_string_lossy),
                "version": env!("CARGO_PKG_VERSION"),
                "completed_at": epoch_seconds(ops.now()),
                "entries": report.entries,
                "bytes": report.bytes,
                "elapsed_ms": report.elapsed.as_millis(),
                "skipped": skipped_entries(report).collect::<Vec<_>>(),
                "changed_during_copy": changed,
                "rekeyed": report.rekeyed,
                "set_aside": set_asides.first(),
                "set_asides": set_asides,
                "carried_over": carried_over,
            }),
        )
    }
}

fn skipped_entries(report: &Report) -> impl Iterator<Item = Value> {
    report
        .skipped
        .iter()
        .map(|(path, reason)| json!({ "path": path.to_string_lossy(), "reason": reason }))
}

fn merge_skips(skips: &mut Vec<Value>, additions: impl Iterator<Item = Value>) -> bool {
    let before = skips.len();
    for addition in additions {
        if !skips.iter().any(|skip| skip["path"] == addition["path"]) {
            skips.push(addition);
        }
    }
    skips.len() != before
}

fn regular_parents(root: &Path, relative: &Path) -> io::Result<bool> {
    let mut components = relative.components().peekable();
    let mut parent = root.to_owned();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Ok(false);
        };
        if components.peek().is_none() {
            return Ok(true);
        }
        parent.push(name);
        match fs::symlink_metadata(&parent) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

fn migrate_root_with(old: &Path, new: &Path, ops: &dyn Ops) -> Outcome {
    Paths::new(old, new, new)
        .and_then(|paths| paths.run(ops))
        .unwrap_or_else(Outcome::Failed)
}

fn old_directory(path: &Path) -> io::Result<Option<PathBuf>> {
    match fs::symlink_metadata(path) {
        Ok(_) if fs::metadata(path)?.is_dir() => path.canonicalize().map(Some),
        Ok(_) => Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Migration source is not a directory",
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Inspect each component before following symlinks. The final canonical
/// path alone cannot show that removing a staging alias would break the source.
fn traverses(source: &Path, protected: &[&Path]) -> io::Result<bool> {
    let mut tail = std::path::absolute(source)?;
    let mut resolved = PathBuf::new();
    let protected: Vec<_> = protected
        .iter()
        .filter_map(|path| fs::symlink_metadata(path).ok())
        .map(|metadata| (metadata.dev(), metadata.ino()))
        .collect();
    for _ in 0..40 {
        let mut components = tail.components();
        let mut link = None;
        while let Some(component) = components.next() {
            match component {
                Component::RootDir => resolved = PathBuf::from("/"),
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::Normal(part) => {
                    resolved.push(part);
                    let metadata = fs::symlink_metadata(&resolved)?;
                    if protected.contains(&(metadata.dev(), metadata.ino())) {
                        return Ok(true);
                    }
                    if metadata.is_symlink() {
                        link = Some(fs::read_link(&resolved)?.join(components.as_path()));
                        resolved.pop();
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(next) = link else {
            return Ok(false);
        };
        tail = next;
    }
    Err(io::Error::other("Too many symlinks in migration source"))
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn has_marker(root: &Path) -> io::Result<bool> {
    match fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => match fs::symlink_metadata(root.join(MARKER)) {
            Ok(marker) => Ok(marker.is_file()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        },
        Ok(_) => Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn lock_current(path: &Path) -> io::Result<File> {
    loop {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).mode(0o600);
        #[cfg(target_os = "macos")]
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let lock = options.open(path)?;
        let opened = lock.metadata()?;
        if opened.nlink() == 0 {
            continue;
        }
        if !opened.is_file() || opened.nlink() != 1 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid migration lock",
            ));
        }
        lock.lock()?;
        // An earlier owner can unlink while we wait. A waiter on that inode
        // must reopen the path before using staging or the pending record.
        if fs::symlink_metadata(path)
            .is_ok_and(|current| (current.dev(), current.ino()) == (opened.dev(), opened.ino()))
        {
            return Ok(lock);
        }
    }
}

struct Walk<'a> {
    old: &'a Path,
    legacy: Option<&'a Path>,
    new_final: &'a Path,
    ops: &'a dyn Ops,
    report: &'a mut Report,
    directories: Vec<(PathBuf, Metadata)>,
}

impl Walk<'_> {
    fn skip(&mut self, path: &Path, reason: impl ToString) {
        let relative = path.strip_prefix(self.old).expect("source entry");
        self.report
            .skipped
            .push((relative.to_owned(), reason.to_string()));
    }

    fn directory(&mut self, source: &Path, target: &Path, metadata: Metadata) -> io::Result<()> {
        let children = match fs::read_dir(source) {
            Ok(children) => children,
            Err(error) if source == self.old => return Err(error),
            Err(error) => {
                self.skip(source, error);
                return Ok(());
            }
        };
        if source != self.old {
            create_private_dir(target)?;
            self.report.entries += 1;
        }
        self.directories.push((target.to_owned(), metadata));
        for child in children {
            match child {
                Ok(child) => {
                    let path = child.path();
                    self.entry(&path, &target.join(child.file_name()))
                        .map_err(|error| {
                            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                        })?;
                }
                Err(error) => self.skip(source, error),
            }
        }
        Ok(())
    }

    fn entry(&mut self, source: &Path, target: &Path) -> io::Result<()> {
        let metadata = match fs::symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.skip(source, error);
                return Ok(());
            }
        };
        if metadata.is_dir() {
            return self.directory(source, target, metadata);
        }
        if metadata.is_symlink() {
            match fs::read_link(source) {
                Ok(text) => {
                    let dir = source.parent().expect("link parent");
                    symlink(
                        plan_link(self.old, self.legacy, self.new_final, dir, &text),
                        target,
                    )?;
                    self.report.entries += 1;
                }
                Err(error) => self.skip(source, error),
            }
        } else if metadata.is_file() {
            self.regular_file(source, target)?;
        } else {
            self.skip(source, "special file");
        }
        Ok(())
    }

    fn regular_file(&mut self, source: &Path, target: &Path) -> io::Result<()> {
        for retried in [false, true] {
            let (mut file, before) = match open_source(source) {
                Ok(opened) => opened,
                Err(error) => {
                    self.skip(source, error);
                    return Ok(());
                }
            };
            let copied = match self.ops.copy(&mut file, target) {
                Ok(copied) => copied,
                Err(CopyError::Source(error)) => {
                    remove_file(target)?;
                    self.skip(source, error);
                    return Ok(());
                }
                Err(CopyError::Destination(error)) => return Err(error),
            };
            let after = fs::symlink_metadata(source).ok().filter(Metadata::is_file);
            match copy_decision(&before, after.as_ref(), retried) {
                CopyDecision::Retry => {
                    remove_file(target)?;
                    continue;
                }
                CopyDecision::Changed => self.report.changed_during_copy.push(
                    source
                        .strip_prefix(self.old)
                        .expect("source entry")
                        .to_owned(),
                ),
                CopyDecision::Done => {}
            }
            fs::set_permissions(target, Permissions::from_mode(0o600))?;
            finish_file(target, &before, copied, self.ops)?;
            self.report.entries += 1;
            self.report.bytes += fs::metadata(target)?.len();
            break;
        }
        Ok(())
    }
}

fn open_source(path: &Path) -> io::Result<(File, Metadata)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("Source is no longer a regular file"));
    }
    Ok((file, metadata))
}

fn finish_file(
    path: &Path,
    metadata: &Metadata,
    copied: CopyKind,
    ops: &dyn Ops,
) -> io::Result<()> {
    let file = restore_metadata(path, metadata)?;
    if matches!(copied, CopyKind::Stream) {
        ops.sync(&file, path)?;
    }
    Ok(())
}

fn restore_metadata(path: &Path, metadata: &Metadata) -> io::Result<File> {
    let file = File::open(path)?;
    let times = FileTimes::new()
        .set_accessed(metadata.accessed()?)
        .set_modified(metadata.modified()?);
    file.set_times(times)?;
    file.set_permissions(metadata.permissions())?;
    Ok(file)
}

#[derive(Debug, PartialEq, Eq)]
enum CopyDecision {
    Done,
    Retry,
    Changed,
}

fn copy_decision(before: &Metadata, after: Option<&Metadata>, retried: bool) -> CopyDecision {
    if after.is_some_and(|after| {
        (before.len(), before.mtime(), before.mtime_nsec())
            == (after.len(), after.mtime(), after.mtime_nsec())
    }) {
        CopyDecision::Done
    } else if retried || after.is_none() {
        // A complete copy of the opened file already exists. Retrying a missing
        // or replaced non-file path would discard the only copy we can make.
        CopyDecision::Changed
    } else {
        CopyDecision::Retry
    }
}

fn plan_link(
    old: &Path,
    legacy: Option<&Path>,
    new: &Path,
    directory: &Path,
    text: &Path,
) -> PathBuf {
    if text.is_absolute() {
        let resolved = resolve_existing(text);
        for root in legacy.into_iter().chain([old]) {
            if let Ok(relative) = resolved.strip_prefix(root) {
                return new.join(relative);
            }
        }
    } else if let Ok(resolved) = directory.join(text).canonicalize()
        && let Ok(relative_dir) = directory.strip_prefix(old)
    {
        if let Some(legacy) = legacy
            && let Ok(relative) = resolved.strip_prefix(legacy)
        {
            return new.join(relative);
        }
        let candidate = new.join(relative_dir).join(text);
        if let Ok(relative) = resolved.strip_prefix(old) {
            let target = new.join(relative);
            if normalize_components(PathBuf::new(), &candidate) != target {
                return target;
            }
        } else if old.parent() != new.parent() && resolved != resolve_existing(&candidate) {
            return resolved;
        }
    }
    text.to_owned()
}

/// Resolve aliases such as /var and /tmp even when the link target is missing.
fn resolve_existing(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if let Ok(resolved) = ancestor.canonicalize() {
            let suffix = path.strip_prefix(ancestor).expect("ancestor prefix");
            return normalize_components(resolved, suffix);
        }
    }
    path.to_owned()
}

fn normalize_components(mut base: PathBuf, path: &Path) -> PathBuf {
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => base.push(component.as_os_str()),
            Component::ParentDir => {
                base.pop();
            }
            _ => {}
        }
    }
    base
}

fn rekey_scratches(staging: &Path, old: &Path, new: &Path, ops: &dyn Ops) -> io::Result<usize> {
    let scratches = staging.join("scratches");
    let index = staging.join("local-history");
    if [
        &scratches,
        &index,
        &index.join("v1"),
        &index.join("v1/files"),
    ]
    .into_iter()
    .any(|path| !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
    {
        return Ok(0);
    }
    let index = index.join("v1/files");
    let mut directories = vec![scratches];
    let mut rekeyed = 0;
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                directories.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                let relative = path.strip_prefix(staging).expect("scratch in staging");
                let old_key = crate::path_key(&old.join(relative));
                let new_key = crate::path_key(&new.join(relative));
                let source = index.join(format!("{old_key}.json"));
                let target = index.join(format!("{new_key}.json"));
                if fs::symlink_metadata(&source).is_ok_and(|metadata| metadata.is_file())
                    && !present(&target)?
                {
                    let (mut file, metadata) = open_source(&source)?;
                    let copied = ops.copy(&mut file, &target)?;
                    finish_file(&target, &metadata, copied, ops)?;
                    rekeyed += 1;
                }
            }
        }
    }
    Ok(rekeyed)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn remove_staging(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            // A completed stage can contain non-writable directories.
            fs::set_permissions(path, Permissions::from_mode(0o700))?;
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    remove_staging(&entry.path())?;
                }
            }
            fs::remove_dir_all(path)
        }
        Ok(_) => remove_file(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().expect("JSON parent"))?;
    serde_json::to_writer_pretty(&mut staged, value)?;
    staged.write_all(b"\n")?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn epoch_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn rename_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let source = CString::new(source.as_os_str().as_bytes())?;
        let destination = CString::new(destination.as_os_str().as_bytes())?;
        // SAFETY: both C strings are live and name filesystem paths.
        if unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) }
            == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if present(destination)? {
            return Err(ErrorKind::AlreadyExists.into());
        }
        fs::rename(source, destination)
    }
}

#[cfg(test)]
#[path = "../tests/support/migration_snapshot.rs"]
mod migration_snapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use migration_snapshot::snapshot;
    use std::cell::Cell;

    struct Roots {
        _temp: tempfile::TempDir,
        old: PathBuf,
        new: PathBuf,
    }

    impl Roots {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let old = temp.path().join("Tempest");
            let new = temp.path().join("Fogbow");
            fs::create_dir(&old).unwrap();
            Self {
                _temp: temp,
                old,
                new,
            }
        }

        fn paths(&self) -> Paths<'_> {
            Paths::new(&self.old, &self.new, &self.new).unwrap()
        }
    }

    #[test]
    fn hard_destination_failure_keeps_pending_and_rolls_back_failed_publication() {
        struct FullDisk(Cell<u8>);
        impl Ops for FullDisk {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                self.0.set(self.0.get() + 1);
                if self.0.get() == 3 {
                    assert!(
                        target
                            .parent()
                            .unwrap()
                            .with_file_name(".Fogbow.migration-pending.json")
                            .is_file()
                    );
                    assert_eq!(
                        target
                            .parent()
                            .unwrap()
                            .metadata()
                            .unwrap()
                            .permissions()
                            .mode()
                            & 0o777,
                        0o700
                    );
                    assert!(!target.parent().unwrap().with_file_name("Fogbow").exists());
                    fs::write(target, b"partial")?;
                    return Err(io::Error::from(ErrorKind::StorageFull).into());
                }
                copy_bytes(source, target)
            }
        }
        let roots = Roots::new();
        for name in ["one", "two", "three"] {
            fs::write(roots.old.join(name), name).unwrap();
        }
        let before = snapshot(&roots.old);
        let outcome = migrate_root_with(&roots.old, &roots.new, &FullDisk(Cell::new(0)));
        assert!(
            matches!(&outcome, Outcome::Failed(error) if error.kind() == ErrorKind::StorageFull),
            "{outcome:?}"
        );
        assert_eq!(snapshot(&roots.old), before);
        assert!(!roots.new.exists());
        let paths = roots.paths();
        assert!(!paths.staging.exists());
        assert!(!paths.lock.exists());
        let pending: Value = serde_json::from_slice(&fs::read(&paths.pending).unwrap()).unwrap();
        assert_eq!(pending["state"], "failed");
        assert!(
            pending["error"]
                .as_str()
                .unwrap()
                .contains(&io::Error::from(ErrorKind::StorageFull).to_string())
        );

        struct RejectPublication;
        impl Ops for RejectPublication {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                copy_bytes(source, target)
            }

            fn now(&self) -> SystemTime {
                UNIX_EPOCH + Duration::from_secs(1234)
            }

            fn publish(&self, _: &Path, new: &Path) -> io::Result<()> {
                assert!(!new.exists());
                assert_eq!(
                    fs::read(new.with_file_name("Fogbow.before-migration-1234-2/session")).unwrap(),
                    b"keep me"
                );
                Err(ErrorKind::PermissionDenied.into())
            }
        }
        fs::create_dir(&roots.new).unwrap();
        fs::write(roots.new.join("session"), b"keep me").unwrap();
        let session = snapshot(&roots.new);
        let collision = roots.new.with_file_name("Fogbow.before-migration-1234");
        fs::create_dir(&collision).unwrap();
        let earlier = snapshot(&collision);
        let outcome = migrate_root_with(&roots.old, &roots.new, &RejectPublication);
        assert!(
            matches!(&outcome, Outcome::Failed(error) if error.kind() == ErrorKind::PermissionDenied),
            "{outcome:?}"
        );
        assert_eq!(snapshot(&roots.old), before);
        assert_eq!(snapshot(&roots.new), session);
        assert_eq!(snapshot(&collision), earlier);
        assert!(!paths.staging.exists());
        let pending: Value = serde_json::from_slice(&fs::read(&paths.pending).unwrap()).unwrap();
        assert_eq!(pending["state"], "failed");
        assert!(pending["set_aside"].is_null());
    }

    #[test]
    fn review_r3_recovers_both_set_asides_after_a_second_interruption() {
        struct InterruptedPublication;
        impl Ops for InterruptedPublication {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                copy_bytes(source, target)
            }

            fn now(&self) -> SystemTime {
                UNIX_EPOCH + Duration::from_secs(2)
            }

            fn publish(&self, _: &Path, new: &Path) -> io::Result<()> {
                let pending = fs::read(new.with_file_name(".Fogbow.migration-pending.json"))?;
                let pending: Value = serde_json::from_slice(&pending)?;
                assert_eq!(
                    pending["set_asides"],
                    json!(["Fogbow.before-migration-2", "Fogbow.before-migration-1"])
                );
                // Simulate losing the rollback slot while the new root is parked.
                fs::create_dir(new)?;
                Err(ErrorKind::AlreadyExists.into())
            }
        }

        let roots = Roots::new();
        let first_name = "Fogbow.before-migration-1";
        let second_name = "Fogbow.before-migration-2";
        let first = roots.new.with_file_name(first_name);
        let second = roots.new.with_file_name(second_name);
        fs::create_dir(&first).unwrap();
        fs::write(first.join("first-only"), b"first").unwrap();
        fs::write(first.join("overlap"), b"older").unwrap();
        let paths = roots.paths();
        write_json(
            &paths.pending,
            &json!({"state": "copying", "set_aside": first_name}),
        )
        .unwrap();
        fs::create_dir(&roots.new).unwrap();
        fs::write(roots.new.join("second-only"), b"second").unwrap();
        fs::write(roots.new.join("overlap"), b"newer").unwrap();
        let old_before = snapshot(&roots.old);
        let first_before = snapshot(&first);
        let second_before = snapshot(&roots.new);

        let outcome = migrate_root_with(&roots.old, &roots.new, &InterruptedPublication);
        assert!(
            matches!(&outcome, Outcome::Failed(error) if error.to_string().contains("could not restore")),
            "{outcome:?}"
        );
        fs::remove_dir(&roots.new).unwrap();

        let outcome = migrate_root(&roots.old, &roots.new);
        assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
        assert_eq!(
            fs::read(roots.new.join("first-only")).as_deref().ok(),
            Some(b"first".as_slice())
        );
        assert_eq!(fs::read(roots.new.join("second-only")).unwrap(), b"second");
        assert_eq!(fs::read(roots.new.join("overlap")).unwrap(), b"newer");
        assert_eq!(
            paths.marker().unwrap().unwrap()["set_asides"],
            json!([second_name, first_name])
        );
        assert_eq!(snapshot(&first), first_before);
        assert_eq!(snapshot(&second), second_before);
        assert_eq!(snapshot(&roots.old), old_before);
    }

    #[test]
    fn review_r4_retries_a_child_after_interruption_following_top_up_publication() {
        struct InterruptTopUp<'a>(&'a Path, Cell<bool>);
        impl Ops for InterruptTopUp<'_> {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                if target.ends_with("child") {
                    return Err(CopyError::Source(ErrorKind::PermissionDenied.into()));
                }
                copy_bytes(source, target)
            }

            fn sync(&self, file: &File, path: &Path) -> io::Result<()> {
                if path.canonicalize()? == self.0
                    && path.join("nested/healthy").is_file()
                    && !self.1.replace(true)
                {
                    return Err(io::Error::other("interrupted after top-up publication"));
                }
                file.sync_all()
            }
        }

        let roots = Roots::new();
        // A special entry produces the same parent skip as an unreadable directory.
        let nested = roots.old.join("nested");
        drop(std::os::unix::net::UnixListener::bind(&nested).unwrap());
        let outcome = migrate_root(&roots.old, &roots.new);
        let Outcome::Migrated(report) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(report.skipped[0].0, Path::new("nested"));
        fs::remove_file(&nested).unwrap();
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("child"), b"child").unwrap();
        fs::write(nested.join("healthy"), b"healthy").unwrap();
        let before = snapshot(&roots.old);

        let destination = roots.new.canonicalize().unwrap();
        let outcome = migrate_root_with(
            &roots.old,
            &roots.new,
            &InterruptTopUp(&destination, Cell::new(false)),
        );
        assert!(
            matches!(&outcome, Outcome::Failed(error) if error.to_string() == "interrupted after top-up publication"),
            "{outcome:?}"
        );
        assert_eq!(
            fs::read(roots.new.join("nested/healthy")).unwrap(),
            b"healthy"
        );
        assert!(!roots.new.join("nested/child").exists());
        let marker = roots.paths().marker().unwrap().unwrap();
        assert!(
            marker["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .any(|skip| { skip["path"] == "nested/child" })
        );

        let outcome = migrate_root(&roots.old, &roots.new);
        assert!(matches!(outcome, Outcome::AlreadyPresent), "{outcome:?}");
        assert_eq!(
            fs::read(roots.new.join("nested/child")).as_deref().ok(),
            Some(b"child".as_slice())
        );
        assert_eq!(
            roots.paths().marker().unwrap().unwrap()["skipped"],
            json!([])
        );
        assert_eq!(snapshot(&roots.old), before);
    }

    #[test]
    fn syncs_copied_files_and_directories_before_committing_the_marker() {
        struct SyncTrace {
            events: std::cell::RefCell<Vec<String>>,
            parent: PathBuf,
        }
        impl Ops for SyncTrace {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                copy_bytes(source, target)
            }

            fn sync(&self, file: &File, path: &Path) -> io::Result<()> {
                let relative = path.strip_prefix(&self.parent).unwrap();
                let event = if relative.as_os_str().is_empty() {
                    assert!(path.join("Fogbow").join(MARKER).is_file());
                    if path.join(".Fogbow.migration-pending.json").is_file() {
                        "parent with pending".to_owned()
                    } else {
                        "parent without pending".to_owned()
                    }
                } else {
                    relative.to_string_lossy().into_owned()
                };
                self.events.borrow_mut().push(event);
                file.sync_all()
            }

            fn publish(&self, stage: &Path, new: &Path) -> io::Result<()> {
                self.events.borrow_mut().push("publish".to_owned());
                rename_exclusive(stage, new)
            }
        }
        let roots = Roots::new();
        fs::create_dir(roots.old.join("nested")).unwrap();
        fs::write(roots.old.join("nested/data"), b"copy").unwrap();
        let ops = SyncTrace {
            events: Default::default(),
            parent: roots.old.parent().unwrap().to_owned(),
        };
        let outcome = migrate_root_with(&roots.old, &roots.new, &ops);
        assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
        assert_eq!(
            ops.events.into_inner(),
            [
                ".Fogbow.migrating/nested/data",
                ".Fogbow.migrating/nested",
                ".Fogbow.migrating",
                "publish",
                "parent with pending",
                "parent without pending",
            ],
        );
    }

    #[test]
    fn read_error_after_partial_copy_does_not_publish_the_partial_file() {
        struct ReadFailure(bool);

        impl Read for ReadFailure {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                buffer[0] = b'a';
                Ok(1)
            }
        }

        struct FaultySource;
        impl Ops for FaultySource {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                if target.ends_with("faulty") {
                    return copy_bytes(&mut ReadFailure(false), target);
                }
                copy_bytes(source, target)
            }
        }

        let roots = Roots::new();
        fs::write(roots.old.join("faulty"), b"old data").unwrap();
        fs::write(roots.old.join("healthy"), b"healthy").unwrap();
        let outcome = migrate_root_with(&roots.old, &roots.new, &FaultySource);
        let Outcome::Migrated(report) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(report.skipped[0].0, Path::new("faulty"));
        assert!(!roots.new.join("faulty").exists());
        assert_eq!(fs::read(roots.new.join("healthy")).unwrap(), b"healthy");
        assert!(matches!(
            migrate_root(&roots.old, &roots.new),
            Outcome::AlreadyPresent
        ));
        assert_eq!(fs::read(roots.new.join("faulty")).unwrap(), b"old data");
    }

    #[test]
    fn non_clone_copy_preserves_file_and_directory_times() {
        struct Stream;
        impl Ops for Stream {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                copy_bytes(source, target)
            }
        }
        let roots = Roots::new();
        let directory = roots.old.join("subdir");
        fs::create_dir(&directory).unwrap();
        let file = directory.join("file");
        fs::write(&file, b"data").unwrap();
        let modified = UNIX_EPOCH + Duration::new(1_500_000_000, 100);
        let accessed = modified + Duration::from_secs(33);
        for path in [&file, &directory] {
            File::open(path)
                .unwrap()
                .set_times(
                    FileTimes::new()
                        .set_modified(modified)
                        .set_accessed(accessed),
                )
                .unwrap();
        }
        let timed = snapshot(&roots.old);
        for path in [&file, &directory] {
            File::open(path)
                .unwrap()
                .set_times(FileTimes::new().set_accessed(accessed))
                .unwrap();
        }
        let outcome = migrate_root_with(&roots.old, &roots.new, &Stream);
        assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
        for path in ["subdir", "subdir/file"] {
            let metadata = fs::metadata(roots.new.join(path)).unwrap();
            assert_eq!(metadata.modified().unwrap(), modified);
            assert_eq!(metadata.accessed().unwrap(), accessed);
        }
        let mut copied = snapshot(&roots.new);
        copied.remove(Path::new(MARKER));
        assert_eq!(copied, timed);
        assert_eq!(snapshot(&roots.old), timed);
    }

    #[test]
    fn changing_source_is_copied_once_more_and_recorded_if_still_changing() {
        struct Writer<'a> {
            path: &'a Path,
            copies: Cell<u8>,
        }
        impl Ops for Writer<'_> {
            fn copy(&self, source: &mut File, target: &Path) -> Result<CopyKind, CopyError> {
                let copied = copy_bytes(source, target)?;
                self.copies.set(self.copies.get() + 1);
                // Simulate an independent writer after the stream completes.
                OpenOptions::new()
                    .append(true)
                    .open(self.path)?
                    .write_all(b"+")?;
                Ok(copied)
            }
        }
        let roots = Roots::new();
        let file = roots.old.join("active");
        fs::write(&file, b"a").unwrap();
        let before = fs::metadata(&file).unwrap();
        fs::write(&file, b"ab").unwrap();
        let after = fs::metadata(&file).unwrap();
        assert_eq!(
            copy_decision(&before, Some(&before), false),
            CopyDecision::Done
        );
        assert_eq!(
            copy_decision(&before, Some(&after), false),
            CopyDecision::Retry
        );
        assert_eq!(
            copy_decision(&before, Some(&after), true),
            CopyDecision::Changed
        );
        let mut old = snapshot(&roots.old);
        old.remove(Path::new("active"));
        let writer = Writer {
            path: &file,
            copies: Cell::new(0),
        };
        let outcome = migrate_root_with(&roots.old, &roots.new, &writer);
        let Outcome::Migrated(report) = outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(writer.copies.get(), 2);
        assert_eq!(report.changed_during_copy, [PathBuf::from("active")]);
        let marker: Value =
            serde_json::from_slice(&fs::read(roots.new.join(MARKER)).unwrap()).unwrap();
        assert_eq!(marker["changed_during_copy"], json!(["active"]));
        assert_eq!(fs::read(roots.new.join("active")).unwrap(), b"ab+");
        assert_eq!(fs::read(&file).unwrap(), b"ab++");
        let mut current = snapshot(&roots.old);
        current.remove(Path::new("active"));
        assert_eq!(current, old);
    }

    #[test]
    fn link_plan_preserves_text_except_for_relocation_rules() {
        let roots = Roots::new();
        let old = roots.old.canonicalize().unwrap();
        let parent = old.parent().unwrap();
        let external = parent.join("external");
        let new = parent.join("Fogbow");
        fs::write(&external, b"outside").unwrap();
        fs::write(old.join("inside"), b"inside").unwrap();
        let before = snapshot(&old);
        let moved = parent.join("elsewhere/Fogbow");
        let cases = [
            (&new, old.join("inside"), new.join("inside")),
            (&new, "inside".into(), "inside".into()),
            (&new, external.clone(), external.clone()),
            (&new, "../external".into(), "../external".into()),
            (&moved, "../external".into(), external),
            (&new, "dangling".into(), "dangling".into()),
            (&moved, "../dangling".into(), "../dangling".into()),
            (
                &new,
                old.join("missing/descendant"),
                new.join("missing/descendant"),
            ),
        ];
        for (new, text, expected) in cases {
            assert_eq!(
                plan_link(&old, None, new, &old, &text),
                expected,
                "{}",
                text.display()
            );
        }
        assert_eq!(snapshot(&old), before);
    }
}
