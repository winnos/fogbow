//! Applies the Find window's selected replacement ranges against their source revisions.
use crate::{
    find_window::{Focus, result_file},
    foundation::Foundation,
    state::{
        dock::ToolWindowId,
        documents::DocumentId,
        file_policy::FileMode,
        find_results::{
            ReplaceFile, ReplaceOutcome, ReplacePlan, ReplacedFile, RowKey, SessionId, TextQuery,
        },
    },
};
use futures::StreamExt;
use gpui::{Context, Window};
use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read},
    ops::Range,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
};
#[cfg(test)]
use tempest_history::Retention;
use tempest_history::{EventKind, HistoryStore};
use tempest_project::{
    FileFingerprint, FileSelection, ReplaceOutcome as DiskOutcome, ReplaceRequest, SearchRequest,
    atomic::StagedWrite, replace_in_files_with_staged_bytes, search_project_with_overlay,
};
use tempest_text::{
    Buffer, EditKind, ReplaceTemplate, SearchQuery, SelectionSet, Transaction, replace_transaction,
};

const MAX_DISK_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Host {
    pub confirmation: Option<Confirmation>,
    pub running: Option<(SessionId, Arc<()>)>,
    #[cfg(test)]
    pub before_publish: Option<Box<dyn FnOnce()>>,
}

pub(crate) struct Confirmation {
    session: SessionId,
    epoch: u64,
    scope: Option<RowKey>,
    plan: ReplacePlan,
}

impl Confirmation {
    pub(crate) fn message(&self) -> String {
        let (replacements, files) = self.plan.counts();
        let closed = self.plan.closed.len();
        let question = format!(
            "Replace {replacements} in {files} {}?",
            if files == 1 { "file" } else { "files" }
        );
        let warning = if closed == 1 {
            "1 file is not open and cannot be undone in Tempest.".into()
        } else {
            format!("{closed} files are not open and cannot be undone in Tempest.")
        };
        format!("{question} {warning}")
    }
}

enum FileOutcome {
    Stale,
    ReadOnly,
    NoHistory,
    Failed(String),
}

impl FileOutcome {
    fn count(self, path: Arc<Path>, outcome: &mut ReplaceOutcome) {
        match self {
            Self::Stale => outcome.stale += 1,
            Self::ReadOnly => outcome.read_only += 1,
            Self::NoHistory => outcome.no_history += 1,
            Self::Failed(error) => outcome.failed.push((path, error)),
        }
    }
}

impl From<io::Error> for FileOutcome {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::ReadOnly,
            io::ErrorKind::NotFound => Self::Stale,
            _ => Self::Failed(error.to_string()),
        }
    }
}

struct Replacement {
    query: SearchQuery,
    template: ReplaceTemplate,
}

impl Replacement {
    fn from_query(query: &TextQuery) -> Option<Self> {
        let search = SearchQuery::new(&query.pattern, query.options).ok()??;
        let template = ReplaceTemplate::parse(query.replace.as_deref()?, &search).ok()?;
        Some(Self {
            query: search,
            template,
        })
    }

    fn transaction(
        &self,
        buffer: &Buffer,
        selections: &SelectionSet,
        ranges: Vec<Range<usize>>,
    ) -> Result<Transaction, FileOutcome> {
        let edits = ranges
            .into_iter()
            .map(|range| {
                let text =
                    self.query
                        .replacement_for_match(buffer, range.clone(), &self.template)?;
                Some((range, text))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(FileOutcome::Stale)?;
        replace_transaction(buffer, selections, &edits).map_err(|_| FileOutcome::Stale)
    }
}

enum RefreshSource {
    Open(Buffer, (DocumentId, u64)),
    Disk(u64),
}

struct AppliedFile {
    edits: Vec<(Range<usize>, usize)>,
    source: RefreshSource,
}

fn edit_lengths(tx: &Transaction) -> Vec<(Range<usize>, usize)> {
    tx.changes
        .iter()
        .map(|edit| (edit.range.clone(), edit.text().len()))
        .collect()
}

impl Foundation {
    pub(crate) fn find_replace_ready(&self) -> bool {
        let host = &self.find_window;
        host.replace.running.is_none()
            && host.root == self.canonical_file_operation_root
            && host
                .window
                .active()
                .is_some_and(|session| session.can_replace())
            && host.text_query_current()
    }

    pub(crate) fn find_replace_all_ready(&self) -> bool {
        self.find_replace_ready()
            && self
                .find_window
                .window
                .active()
                .is_some_and(|session| !session.results_capped())
    }

    fn find_replace_plan(&self, scope: Option<&RowKey>) -> ReplacePlan {
        let host = &self.find_window;
        let root = host.root.as_ref().unwrap();
        host.window
            .active()
            .unwrap()
            .plan_replacements(scope, |relative| {
                let absolute = root.join(relative);
                self.documents
                    .tabs
                    .iter()
                    .find(|doc| doc.matches_file_path(&absolute))
                    .map(|doc| doc.id)
            })
    }

    pub(crate) fn request_find_replace(
        &mut self,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        if !self.find_replace_ready() || (all && !self.find_replace_all_ready()) {
            return;
        }
        let session = self.find_window.window.active().unwrap();
        let scope = if all {
            None
        } else if let Some(key) = session.selected.clone() {
            Some(key)
        } else {
            return;
        };
        let plan = self.find_replace_plan(scope.as_ref());
        if plan.counts().1 == 0 {
            return;
        }
        let pending = Confirmation {
            session: session.id,
            epoch: session.run.epoch,
            scope,
            plan,
        };
        if !self.dock.showing(ToolWindowId::Find) {
            self.toggle_tool_window(ToolWindowId::Find, window, cx);
        }
        if pending.plan.closed.is_empty() {
            self.apply_find_replace(pending, cx);
        } else {
            self.find_window.replace.confirmation = Some(pending);
            self.focus_find_window(Focus::ConfirmReplace, window, cx);
        }
    }

    pub(crate) fn confirm_find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut pending) = self.find_window.replace.confirmation.take() else {
            return;
        };
        self.focus_find_window(Focus::Tree, window, cx);
        if !self.find_replace_ready()
            || (pending.scope.is_none() && !self.find_replace_all_ready())
            || !self.find_window.window.active().is_some_and(|session| {
                session.id == pending.session && session.run.epoch == pending.epoch
            })
        {
            return;
        }
        let plan = self.find_replace_plan(pending.scope.as_ref());
        if plan.counts().1 == 0 {
            return;
        }
        if plan != pending.plan && !plan.closed.is_empty() {
            pending.plan = plan;
            self.find_window.replace.confirmation = Some(pending);
            self.focus_find_window(Focus::ConfirmReplace, window, cx);
            return;
        }
        pending.plan = plan;
        self.apply_find_replace(pending, cx);
    }

    pub(crate) fn cancel_find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_window.replace.confirmation = None;
        self.focus_find_window(Focus::Tree, window, cx);
    }

    fn apply_find_replace(&mut self, pending: Confirmation, cx: &mut Context<Self>) {
        let Some((id, query)) = self.find_window.text_query() else {
            return;
        };
        let Some(replacement) = Replacement::from_query(&query) else {
            return;
        };
        let root = self.find_window.root.clone().unwrap();
        let token = Arc::new(());
        self.find_window.replace.running = Some((id, token.clone()));
        let mut outcome = ReplaceOutcome::default();
        let mut applied = HashMap::new();
        for (doc, file) in pending.plan.open {
            let path = file.path.clone();
            match self.replace_open_file(doc, file, &replacement, cx) {
                Ok(file) => {
                    outcome.save_all = true;
                    outcome.replaced += file.edits.len();
                    outcome.files += 1;
                    applied.insert(path, file);
                }
                Err(error) => error.count(path, &mut outcome),
            }
        }
        let retention = crate::local_history::retention(&self.settings);
        let history = self.git.history(retention);
        let recorder = self.history_recorder();
        let trust_directory = self.git.trust_directory().map(Path::to_owned);
        let (publish, mut publications) = futures::channel::mpsc::unbounded::<(
            StagedWrite,
            FileFingerprint,
            Vec<u8>,
            std::sync::mpsc::Sender<io::Result<bool>>,
        )>();
        let (finished, result) = futures::channel::oneshot::channel();
        // The worker waits for each UI-thread rename while file staging stays off the UI thread.
        std::thread::spawn(move || {
            if !pending.plan.closed.is_empty() {
                let history = history.or_else(|| {
                    trust_directory.as_ref().and_then(|directory| {
                        HistoryStore::open(directory, retention).ok().map(Arc::new)
                    })
                });
                applied.extend(replace_closed_files(
                    &root,
                    &query,
                    &replacement,
                    pending.plan.closed,
                    history.as_deref(),
                    &mut outcome,
                    |write, fingerprint, bytes| {
                        let (response, received) = std::sync::mpsc::channel();
                        if publish
                            .unbounded_send((write, fingerprint, bytes, response))
                            .is_err()
                        {
                            return Ok(false);
                        }
                        received.recv().unwrap_or(Ok(false))
                    },
                ));
            }
            let refreshed = refresh_files(&root, &query, applied);
            let _ = finished.send((outcome, refreshed));
        });
        cx.spawn(async move |view, cx| {
            let mut history_group = None;
            while let Some((write, fingerprint, bytes, response)) = publications.next().await {
                let result = view
                    .update(cx, |view, _| {
                        #[cfg(test)]
                        if let Some(before_publish) = view.find_window.replace.before_publish.take()
                        {
                            before_publish();
                        }
                        if view
                            .documents
                            .tabs
                            .iter()
                            .any(|doc| doc.matches_file_path(write.path()))
                        {
                            return Ok(false);
                        }
                        let path = write.path();
                        if !path.canonicalize().is_ok_and(|canonical| canonical == path)
                            || !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
                        {
                            return Ok(false);
                        }
                        let Ok(before) = read_disk(path) else {
                            return Ok(false);
                        };
                        if !fingerprint.matches(&before) {
                            return Ok(false);
                        }
                        let receipt = recorder.as_ref().and_then(|recorder| {
                            let group = history_group.get_or_insert_with(|| {
                                recorder.begin_write_group(
                                    EventKind::Refactor,
                                    "Replace in Files".to_owned(),
                                    Vec::new(),
                                    Vec::new(),
                                )
                            });
                            group.prepare_write(path, Some(before), &bytes)
                        });
                        write.publish()?;
                        if let Some(published) = receipt {
                            published();
                        }
                        Ok(true)
                    })
                    .unwrap_or(Ok(false));
                let _ = response.send(result);
            }
            drop(history_group);
            let Ok((outcome, refreshed)) = result.await else {
                return;
            };
            let _ = view.update(cx, |view, cx| {
                let host = &mut view.find_window;
                if !host
                    .replace
                    .running
                    .as_ref()
                    .is_some_and(|(_, running)| Arc::ptr_eq(running, &token))
                {
                    return;
                }
                host.replace.running = None;
                if let Some(session) = host
                    .window
                    .session_mut(id)
                    .filter(|session| session.run.epoch == pending.epoch)
                {
                    session.refresh_after_replace(refreshed);
                    session.replace_outcome = Some(outcome);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn replace_open_file(
        &mut self,
        id: DocumentId,
        file: ReplaceFile,
        replacement: &Replacement,
        cx: &mut Context<Self>,
    ) -> Result<AppliedFile, FileOutcome> {
        if self.refactor_document_busy(id) {
            return Err(FileOutcome::ReadOnly);
        }
        self.flush_document_syntax(id, cx);
        let now = self.input_now();
        let doc = self.documents.get_mut(id).ok_or(FileOutcome::Stale)?;
        if file.overlay_version.is_none() && file.unavailable_open != Some(id) {
            return Err(FileOutcome::Stale);
        }
        if doc.read_only_reason.is_some()
            || doc.mode != FileMode::Normal
            || doc.view.is_some()
            || !doc.valid_utf8
        {
            return Err(FileOutcome::ReadOnly);
        }
        if file.overlay_version != Some((id, doc.version)) {
            return Err(FileOutcome::Stale);
        }
        let buffer = doc.buffer.as_ref().ok_or(FileOutcome::Stale)?;
        let transaction = replacement.transaction(buffer, &doc.selections, file.ranges)?;
        let edits = edit_lengths(&transaction);
        doc.apply(&transaction, EditKind::Isolated, now)
            .map_err(FileOutcome::Failed)?;
        doc.viewport.borrow_mut().reveal_caret = true;
        let source =
            RefreshSource::Open(doc.buffer.as_ref().unwrap().snapshot(), (id, doc.version));
        self.request_syntax(id, Vec::new(), cx);
        Ok(AppliedFile { edits, source })
    }
}

fn read_disk(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_DISK_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn disk_selection(
    root: &Path,
    file: ReplaceFile,
    history: Option<&HistoryStore>,
    replacement: &Replacement,
) -> Result<(FileSelection, AppliedFile), FileOutcome> {
    let fingerprint = file.fingerprint.ok_or(FileOutcome::Stale)?;
    let path = root.join(&file.path).canonicalize()?;
    if !path.starts_with(root) || path != root.join(&file.path) {
        return Err(FileOutcome::Stale);
    }
    let bytes = read_disk(&path)?;
    if !fingerprint.matches(&bytes) {
        return Err(FileOutcome::Stale);
    }
    if file.read_only || path.metadata()?.permissions().readonly() {
        return Err(FileOutcome::ReadOnly);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| FileOutcome::ReadOnly)?;
    let history = history.ok_or(FileOutcome::NoHistory)?;
    let mut expected = Buffer::new(text);
    let transaction =
        replacement.transaction(&expected, &SelectionSet::caret(0), file.ranges.clone())?;
    let edits = edit_lengths(&transaction);
    transaction
        .apply(&mut expected, &mut SelectionSet::caret(0))
        .map_err(|_| FileOutcome::Stale)?;
    if !HistoryStore::accepts_size(bytes.len()) {
        return Err(FileOutcome::NoHistory);
    }
    // Ok(None) for an accepted size means the newest revision has these bytes.
    history
        .record(&path, &bytes)
        .map_err(|_| FileOutcome::NoHistory)?;
    Ok((
        FileSelection {
            path: file.path.to_path_buf(),
            fingerprint,
            ranges: file.ranges,
        },
        AppliedFile {
            edits,
            source: RefreshSource::Disk(text_hash(&expected.to_string())),
        },
    ))
}

fn text_hash(text: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

fn replace_closed_files(
    root: &Path,
    query: &TextQuery,
    replacement: &Replacement,
    files: Vec<ReplaceFile>,
    history: Option<&HistoryStore>,
    outcome: &mut ReplaceOutcome,
    publish: impl Fn(StagedWrite, FileFingerprint, Vec<u8>) -> io::Result<bool>,
) -> HashMap<Arc<Path>, AppliedFile> {
    let mut prepared = HashMap::new();
    let mut selections = Vec::new();
    for file in files {
        let path = file.path.clone();
        match disk_selection(root, file, history, replacement) {
            Ok((selection, file)) => {
                prepared.insert(path, file);
                selections.push(selection);
            }
            Err(error) => error.count(path, outcome),
        }
    }
    let mut applied = HashMap::new();
    if selections.is_empty() {
        return applied;
    }
    let result = replace_in_files_with_staged_bytes(
        &ReplaceRequest {
            root: root.to_owned(),
            pattern: query.pattern.clone(),
            options: query.options,
            replace_with: query.replace.clone().unwrap(),
            files: selections,
        },
        publish,
    );
    match result {
        Ok(results) => {
            for result in results {
                let path = Arc::<Path>::from(result.path);
                match result.outcome {
                    DiskOutcome::Applied { count } => {
                        outcome.replaced += count;
                        outcome.files += 1;
                        applied.insert(path.clone(), prepared.remove(&path).unwrap());
                    }
                    DiskOutcome::Stale => FileOutcome::Stale.count(path, outcome),
                    DiskOutcome::ReadOnly => FileOutcome::ReadOnly.count(path, outcome),
                    DiskOutcome::Failed(error) => FileOutcome::Failed(error).count(path, outcome),
                }
            }
        }
        Err(error) => {
            for (path, _) in prepared {
                FileOutcome::Failed(error.to_string()).count(path, outcome);
            }
        }
    }
    applied
}

fn refresh_files(
    root: &Path,
    query: &TextQuery,
    applied: HashMap<Arc<Path>, AppliedFile>,
) -> HashMap<Arc<Path>, ReplacedFile> {
    if applied.is_empty() {
        return HashMap::new();
    }
    // Read each affected file through one walk. Exact, root-anchored includes keep
    // the scan out of unrelated files and the callback checks the original paths.
    let include = applied
        .keys()
        .map(|path| {
            let mut glob = String::from("/");
            for ch in path.to_str()?.chars() {
                if matches!(ch, '*' | '?' | '[' | ']' | '{' | '}' | '\\' | '!' | '#') {
                    glob.push('\\');
                }
                glob.push(ch);
            }
            Some(glob)
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    let request = SearchRequest {
        root: root.to_owned(),
        pattern: query.pattern.clone(),
        options: query.options,
        include,
        exclude: Vec::new(),
        include_node_modules: false,
        replace_with: query.replace.clone(),
    };
    let refreshed = Mutex::new(HashMap::new());
    let result = search_project_with_overlay(
        &request,
        &|path| match &applied.get(path)?.source {
            RefreshSource::Open(buffer, _) => Some(buffer.snapshot()),
            RefreshSource::Disk(_) => None,
        },
        &AtomicBool::new(false),
        &|file| {
            let Some(applied) = applied.get(file.path.as_path()) else {
                return;
            };
            let node = match &applied.source {
                RefreshSource::Open(_, version) => Some(result_file(file, Some(*version))),
                RefreshSource::Disk(expected)
                    if disk_matches(root, &file.path, *expected, Some(file.fingerprint)) =>
                {
                    Some(result_file(file, None))
                }
                RefreshSource::Disk(_) => None,
            };
            if let Some(node) = node {
                refreshed.lock().unwrap().insert(node.path.clone(), node);
            }
        },
    );
    let complete = result.is_ok_and(|summary| !summary.capped);
    let mut refreshed = refreshed.into_inner().unwrap();
    applied
        .into_iter()
        .map(|(path, applied)| {
            let file = refreshed.remove(&path);
            let scanned = file.is_some()
                || complete
                    && match applied.source {
                        RefreshSource::Open(_, _) => true,
                        RefreshSource::Disk(expected) => disk_matches(root, &path, expected, None),
                    };
            (
                path,
                ReplacedFile {
                    file,
                    scanned,
                    edits: applied.edits,
                },
            )
        })
        .collect()
}

fn disk_matches(
    root: &Path,
    relative: &Path,
    expected: u64,
    fingerprint: Option<tempest_project::FileFingerprint>,
) -> bool {
    let path = root.join(relative);
    path.canonicalize().is_ok_and(|canonical| canonical == path)
        && read_disk(&path).is_ok_and(|bytes| {
            fingerprint.is_none_or(|fingerprint| fingerprint.matches(&bytes))
                && std::str::from_utf8(&bytes)
                    .is_ok_and(|text| text_hash(&text.replace("\r\n", "\n")) == expected)
        })
}

pub(crate) fn outcome_text(outcome: &ReplaceOutcome) -> String {
    use std::fmt::Write as _;
    let mut text = format!(
        "Replaced {} in {} {}",
        outcome.replaced,
        outcome.files,
        if outcome.files == 1 { "file" } else { "files" }
    );
    if outcome.stale > 0 {
        write!(
            text,
            " · {} changed since the preview, rerun to include them",
            outcome.stale
        )
        .unwrap();
    }
    if outcome.read_only > 0 {
        write!(text, " · {} read-only", outcome.read_only).unwrap();
    }
    if outcome.no_history > 0 {
        write!(
            text,
            " · {} {} unwritten because local history could not record them",
            outcome.no_history,
            if outcome.no_history == 1 {
                "file"
            } else {
                "files"
            }
        )
        .unwrap();
    }
    if let Some((path, error)) = outcome.failed.first() {
        write!(
            text,
            " · {} failed ({}: {})",
            outcome.failed.len(),
            path.display(),
            error
        )
        .unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::find_results::{FindWindow, GroupKind, Source, Summary};

    #[gpui::test]
    fn project_replace_respects_the_refactor_reservation(cx: &mut gpui::TestAppContext) {
        use crate::refactor::Origin;
        use crate::refactor_test_support::{Workbench, edit_file};
        use serde_json::json;

        let temp = tempfile::tempdir().unwrap();
        let mut work = Workbench::new(temp.path(), cx);
        let path = work.write("open.ts", "old");
        let id = work.open(&path);
        let plan = work.plan(json!({"documentChanges": [edit_file(&path, 3, "new", None)]}));
        work.update(|view, _, cx| {
            view.start_refactor(plan, Origin::new("Rename"), cx);
            assert!(view.refactor_document_busy(id));
            let version = view.documents.get(id).unwrap().version;
            let file = ReplaceFile {
                path: Arc::from(Path::new("open.ts")),
                ranges: std::iter::once(0..3).collect(),
                read_only: false,
                fingerprint: None,
                overlay_version: Some((id, version)),
                unavailable_open: None,
            };
            let replacement = Replacement::from_query(&TextQuery {
                pattern: "new".into(),
                replace: Some("replacement".into()),
                ..Default::default()
            })
            .unwrap();
            let result = view.replace_open_file(id, file, &replacement, cx);
            assert!(matches!(result, Err(FileOutcome::ReadOnly)));
        });
        work.until("refactor did not finish", |work| {
            !work.read(|view, _| view.file_operation)
        });
        assert_eq!(work.text(id), "new");
        assert_eq!(fs::read(path).unwrap(), b"new");
    }

    #[test]
    fn closed_selection_records_the_revision_before_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("file.txt");
        fs::write(&path, "hit hit").unwrap();
        let query = TextQuery {
            pattern: "hit".into(),
            replace: Some("new".into()),
            ..Default::default()
        };
        let request = SearchRequest {
            root: root.clone(),
            pattern: query.pattern.clone(),
            options: query.options,
            include: vec!["file.txt".into()],
            exclude: Vec::new(),
            include_node_modules: false,
            replace_with: query.replace.clone(),
        };
        let mut window = FindWindow::default();
        window.begin(Source::Text(query.clone()));
        let session = window.active_mut().unwrap();
        let files = Mutex::new(Vec::new());
        tempest_project::search_project(&request, &AtomicBool::new(false), &|file| {
            files
                .lock()
                .unwrap()
                .push((GroupKind::All, result_file(file, None)));
        })
        .unwrap();
        session.receive(files.into_inner().unwrap());
        session.finish(Summary::default());
        let plan = session.plan_replacements(None, |_| None);
        let history = HistoryStore::open(&root.join("support"), Retention::default()).unwrap();
        let file = plan.closed.into_iter().next().unwrap();
        assert!(
            disk_selection(
                &root,
                file,
                Some(&history),
                &Replacement::from_query(&query).unwrap()
            )
            .is_ok()
        );
        assert_eq!(fs::read(&path).unwrap(), b"hit hit");
        let revisions = history.revisions(&path).unwrap();
        assert_eq!(revisions.len(), 1);
        assert_eq!(history.content(&path, revisions[0].id).unwrap(), b"hit hit");
    }
}
