//! Virtualised, token-styled project rows. Blocking directory reads run only on
//! the background executor and arrive as one shared directory vector.
use crate::{
    foundation::Foundation,
    state::tree::{
        FileTint, KeyRemap, ListingCompletion, ListingRequest, NodeKey, PARALLEL_FILTER_THRESHOLD,
        SCRATCHES_KEY, TreeState, file_glyph, filter_entries,
    },
    state::{documents::DocumentId, tooltip::Rect},
    theme_adapter::{ThemeAdapter, color, length, no_fill, rotation},
};
use futures::StreamExt;
use gpui::{prelude::*, *};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use tempest_project::{IgnoreMatcher, ProjectEvent, ProjectWatcher, WatchError};

#[derive(Clone)]
pub struct ContextMenuRequest {
    pub key: NodeKey,
    pub path: PathBuf,
    pub folder: bool,
    pub expanded: bool,
    pub pointer: Rect,
    pub label: Rect,
}

pub struct OpenFileRequest(pub PathBuf);
#[derive(Clone, Copy)]
pub enum TreeScene {
    Main,
    Stress,
    LongName,
    ReactSource(&'static str),
    Web(&'static str),
    Frameworks(&'static str),
    SvelteKitRoutes,
    Python(&'static str),
    Rust(&'static str),
}
#[derive(Default)]
struct RowText {
    last_frame: u64,
    text: SharedString,
    key: Option<(Pixels, TextStyle, Pixels, f32)>,
    layout: TextLayout,
    size: Size<Pixels>,
    #[cfg(test)]
    layouts: usize,
}
struct RevealTarget {
    path: PathBuf,
    owner: WeakEntity<Foundation>,
    document: DocumentId,
}
struct EditRow {
    parent: PathBuf,
    original: Option<PathBuf>,
    owner: WeakEntity<Foundation>,
    _repaint: Subscription,
}

struct EditLayout {
    index: usize,
    depth: usize,
    insert: bool,
    error: Option<SharedString>,
    glyph: (&'static str, crate::state::theme::Color),
    owner: Entity<Foundation>,
}

pub struct ProjectTree {
    pub state: TreeState,
    root: PathBuf,
    focused: bool,
    scroll: UniformListScrollHandle,
    scene: Option<TreeScene>,
    scene_ready: bool,
    pub(crate) context_target: Option<NodeKey>,
    labels: Rc<RefCell<BTreeMap<NodeKey, Rect>>>,
    row_text: RefCell<BTreeMap<NodeKey, Rc<RefCell<RowText>>>>,
    frame: u64,
    matcher: Option<Arc<IgnoreMatcher>>,
    matcher_generation: u64,
    reveal_generation: u64,
    reveal_target: Option<RevealTarget>,
    rescan_pending: bool,
    edit_row: Option<EditRow>,
    select_after_refresh: Option<(PathBuf, bool)>,
    watcher: Option<ProjectWatcher>,
    _watch_task: Option<Task<()>>,
    scratches_root: Option<PathBuf>,
    scratch_listing: Option<Task<()>>,
    scratch_select_after_refresh: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) watcher_probe: Option<Arc<std::sync::atomic::AtomicUsize>>,
    #[cfg(test)]
    pub(crate) watcher_ready: bool,
    pub(crate) sveltekit_manifest_dirty: bool,
    pub(crate) sveltekit_manifest_task: Option<Task<()>>,
    pub(crate) root_manifest_listed: bool,
}
impl EventEmitter<OpenFileRequest> for ProjectTree {}
impl EventEmitter<ContextMenuRequest> for ProjectTree {}
impl EventEmitter<Arc<IgnoreMatcher>> for ProjectTree {}
impl EventEmitter<PackageManifestChanged> for ProjectTree {}

pub(crate) struct PackageManifestChanged;

pub(crate) struct ProjectFilesChanged(pub Arc<[tempest_project::ProjectChange]>);
impl EventEmitter<ProjectFilesChanged> for ProjectTree {}

pub(crate) struct TailwindInputsRescan;
impl EventEmitter<TailwindInputsRescan> for ProjectTree {}

pub(crate) struct ProjectRescan;
impl EventEmitter<ProjectRescan> for ProjectTree {}

impl EventEmitter<StyleConfigChanged> for ProjectTree {}

#[derive(Clone, Copy, Default)]
pub(crate) struct StyleConfigChanged {
    pub editorconfig: bool,
    pub prettier: bool,
    pub eslint: bool,
}

impl StyleConfigChanged {
    pub(crate) const ALL: Self = Self {
        editorconfig: true,
        prettier: true,
        eslint: true,
    };
}

impl ProjectTree {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut tree = Self {
            state: TreeState::new(root.clone()),
            root,
            focused: true,
            scroll: UniformListScrollHandle::new(),
            scene: None,
            scene_ready: false,
            context_target: None,
            labels: Rc::default(),
            row_text: RefCell::default(),
            frame: 0,
            matcher: None,
            matcher_generation: 0,
            reveal_generation: 0,
            reveal_target: None,
            rescan_pending: false,
            edit_row: None,
            select_after_refresh: None,
            watcher: None,
            _watch_task: None,
            scratches_root: None,
            scratch_listing: None,
            scratch_select_after_refresh: None,
            #[cfg(test)]
            watcher_probe: None,
            #[cfg(test)]
            watcher_ready: false,
            sveltekit_manifest_dirty: false,
            sveltekit_manifest_task: None,
            root_manifest_listed: false,
        };
        if let Some(request) = tree.state.request_root() {
            tree.load(request, true, cx);
        }
        tree.build_matcher(cx);
        tree
    }
    fn load(&mut self, request: ListingRequest, measured: bool, cx: &mut Context<Self>) {
        let path = request.path.clone();
        let relative = path.strip_prefix(&self.root).unwrap().to_owned();
        let matcher = self.matcher.clone();
        let requested = measured.then(crate::measurement::now);
        if measured {
            crate::measurement::record(|m| m.listings_requested += 1);
        }
        let task = cx.background_executor().spawn(async move {
            let started = requested.map_or(0., |_| crate::measurement::now());
            let mut phases = None;
            let mut needs_prune = false;
            let mut root_manifest_listed = false;
            let result = if measured && crate::measurement::enabled() {
                tempest_project::list_dir_profiled(path).map(|(entries, profile)| {
                    phases = Some((profile.0, profile.1, profile.2));
                    entries
                })
            } else {
                tempest_project::list_dir(path)
            }
            .inspect(|entries| {
                root_manifest_listed = relative.as_os_str().is_empty()
                    && entries
                        .iter()
                        .any(|entry| entry.name == "package.json" && !entry.is_dir);
            })
            .map(Arc::new)
            .map(|entries| match &matcher {
                Some(matcher) if entries.len() <= PARALLEL_FILTER_THRESHOLD => {
                    filter_entries(entries, &relative, matcher)
                }
                _ => {
                    // Startup adopts before the matcher is ready. Large listings also adopt
                    // first because filtering them can take longer than the directory read.
                    needs_prune = true;
                    entries
                }
            })
            .map_err(|e| e.to_string());
            let finished = requested.map_or(0., |_| crate::measurement::now());
            (
                result,
                needs_prune,
                started,
                finished,
                phases,
                root_manifest_listed,
            )
        });
        cx.spawn(async move |this, cx| {
            let (
                result,
                needs_prune,
                background_started,
                background_finished,
                phases_ms,
                root_manifest_listed,
            ) = task.await;
            let _ = this.update(cx, |this, cx| {
                let first_root = request.key.is_empty() && !this.state.root_loaded();
                let listed_root_manifest =
                    (request.key.is_empty() && result.is_ok()).then_some(root_manifest_listed);
                let to_prune = result.as_ref().ok().filter(|_| needs_prune).cloned();
                let entries = result.as_ref().map_or(0, |entries| entries.len());
                match this.state.complete(&request, result) {
                    ListingCompletion::Applied(remap) => {
                        if let Some(listed) = listed_root_manifest {
                            this.root_manifest_listed = listed;
                        }
                        if let Some(requested) = requested {
                            let completed = crate::measurement::now();
                            crate::measurement::record(|m| {
                                m.listings.push(crate::state::measurement::Listing {
                                    path: request.path.to_string_lossy().into_owned(),
                                    requested,
                                    completed,
                                    background_started,
                                    background_finished,
                                    phases_ms,
                                    entries,
                                    visible: None,
                                })
                            });
                        }
                        if let Some(remap) = remap {
                            this.remap_rows(&remap);
                        }
                        if first_root && this.state.root_loaded() {
                            this.start_watcher(cx);
                            if root_manifest_listed {
                                this.sveltekit_manifest_dirty = true;
                                cx.emit(crate::sveltekit_routes::ManifestListed);
                            }
                        }
                        if let Some(entries) = to_prune {
                            this.prune(request.path.clone(), entries, cx);
                        }
                        this.advance_scene(cx);
                        if this.reveal_target.as_ref().is_some_and(|target| {
                            !target.owner.upgrade().is_some_and(|owner| {
                                owner.read(cx).documents.active().is_some_and(|doc| {
                                    doc.id == target.document && doc.path == target.path
                                })
                            })
                        }) {
                            this.reveal_target = None;
                        }
                        this.advance_reveal(cx);
                        this.finish_file_refresh(&request.path, cx);
                        this.keep_edit_visible(cx);
                        cx.notify();
                    }
                    ListingCompletion::Retry(request) => this.load(request, measured, cx),
                    ListingCompletion::Stale => (),
                }
            });
        })
        .detach();
    }

    fn build_matcher(&mut self, cx: &mut Context<Self>) {
        self.matcher_generation += 1;
        let generation = self.matcher_generation;
        let root = self.root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { IgnoreMatcher::new(&root, false) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.matcher_generation != generation {
                    return;
                }
                let rebuilt = match result {
                    Ok(matcher) => {
                        let matcher = Arc::new(matcher);
                        this.matcher = Some(matcher.clone());
                        cx.emit(matcher);
                        true
                    }
                    Err(error) => {
                        eprintln!("tempest-project-tree: could not read ignore rules: {error}");
                        false
                    }
                };
                if std::mem::take(&mut this.rescan_pending) {
                    this.refresh(this.state.tracked_directories(), cx);
                } else if rebuilt {
                    for path in this.state.tracked_directories() {
                        if let Some(entries) = this.state.listing(&path) {
                            this.prune(path, entries, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn prune(
        &mut self,
        path: PathBuf,
        entries: Arc<Vec<tempest_project::DirectoryEntry>>,
        cx: &mut Context<Self>,
    ) {
        let Some(matcher) = self.matcher.clone() else {
            return;
        };
        let relative = path.strip_prefix(&self.root).unwrap().to_owned();
        let source = entries.clone();
        let filter_matcher = matcher.clone();
        let task = cx
            .background_executor()
            .spawn(async move { filter_entries(entries, &relative, &filter_matcher) });
        cx.spawn(async move |this, cx| {
            let filtered = task.await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .matcher
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &matcher))
                    && let Some(remap) = this.state.prune(&path, &source, filtered)
                {
                    this.remap_rows(&remap);
                    this.advance_scene(cx);
                    this.keep_edit_visible(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn remap_rows(&mut self, remap: &KeyRemap) {
        fn remap_map<T>(rows: &mut BTreeMap<NodeKey, T>, remap: &KeyRemap) {
            *rows = std::mem::take(rows)
                .into_iter()
                .filter_map(|(key, value)| Some((remap.key(key)?, value)))
                .collect();
        }
        self.context_target = self.context_target.take().and_then(|key| remap.key(key));
        remap_map(&mut self.labels.borrow_mut(), remap);
        remap_map(self.row_text.get_mut(), remap);
    }

    fn start_watcher(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        let Some(probe) = self.watcher_probe.clone() else {
            return;
        };
        // Integration tests link the regular library build.
        #[cfg(not(test))]
        if cx.is_test() {
            return;
        }
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        match ProjectWatcher::with_local_input(
            &self.root,
            Some(crate::state::tailwind::SERVER),
            move |event| {
                #[cfg(test)]
                probe.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let _ = sender.unbounded_send(event);
            },
        ) {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(error) => {
                eprintln!("tempest-project-tree: could not start watcher: {error}");
                return;
            }
        }
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this
                    .update(cx, |this, cx| this.handle_watch_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(crate) fn handle_watch_event(
        &mut self,
        event: Result<ProjectEvent, WatchError>,
        cx: &mut Context<Self>,
    ) {
        if let Ok(ProjectEvent::Changes(changes)) = &event
            && let [change] = changes.as_slice()
            && change.path == Path::new(crate::state::tailwind::SERVER)
        {
            cx.emit(crate::tailwind::LocalTailwindInstallChanged(change.clone()));
            return;
        }
        // A rescan and the watcher's ready signal carry no changed paths.
        if matches!(&event, Ok(ProjectEvent::Rescan))
            || matches!(&event, Ok(ProjectEvent::Changes(changes)) if changes.is_empty())
        {
            cx.emit(TailwindInputsRescan);
            cx.emit(ProjectRescan);
        }
        if let Ok(ProjectEvent::Changes(changes)) = &event
            && !changes.is_empty()
        {
            cx.emit(ProjectFilesChanged(changes.clone().into()));
        }
        if matches!(&event, Ok(ProjectEvent::Rescan))
            || matches!(&event, Ok(ProjectEvent::Changes(changes))
                if changes.iter().any(|change| change.path.file_name().is_some_and(|name| name == "package.json")))
        {
            cx.emit(PackageManifestChanged);
        }
        if matches!(&event, Ok(ProjectEvent::Rescan))
            || matches!(&event, Ok(ProjectEvent::Changes(changes)) if changes.iter().any(|change| {
                change.path.file_name().and_then(|name| name.to_str())
                    .is_some_and(tempest_format::is_stylelint_config)
            }))
        {
            cx.emit(crate::stylelint::ConfigChanged);
        }
        match &event {
            Ok(ProjectEvent::Rescan) => cx.emit(StyleConfigChanged::ALL),
            Ok(ProjectEvent::Changes(changes)) => {
                let names = changes
                    .iter()
                    .filter_map(|change| change.path.file_name()?.to_str());
                let mut changed = StyleConfigChanged::default();
                for name in names {
                    changed.include(name);
                }
                if changed.any() {
                    cx.emit(changed);
                }
            }
            _ => {}
        }
        match event {
            Ok(ProjectEvent::Changes(changes)) if changes.is_empty() => {
                self.rebuild_matcher_and_refresh(cx);
                #[cfg(test)]
                {
                    self.watcher_ready = true;
                }
            }
            Ok(ProjectEvent::Changes(changes)) if !self.rescan_pending => {
                let paths = self
                    .state
                    .directories_for_changes(changes.iter().map(|change| change.path.as_path()));
                self.refresh(paths, cx);
            }
            Ok(ProjectEvent::Changes(_)) => (), // The pending rescan refreshes all tracked directories.
            Ok(ProjectEvent::Rescan) => self.rebuild_matcher_and_refresh(cx),
            Err(error) => eprintln!("tempest-project-tree: watcher: {error}"),
        }
    }

    fn rebuild_matcher_and_refresh(&mut self, cx: &mut Context<Self>) {
        self.rescan_pending = true;
        self.build_matcher(cx);
    }

    fn refresh(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if let Some(request) = self.state.refresh(path) {
                self.load(request, false, cx);
            }
        }
    }
    pub(crate) fn begin_edit(
        &mut self,
        parent: PathBuf,
        original: Option<PathBuf>,
        owner: Entity<Foundation>,
        cx: &mut Context<Self>,
    ) {
        if original.is_none()
            && let Some(key) = self.state.key_for_path(&parent)
            && !self.state.is_expanded(&key)
        {
            self.toggle_target(&key, cx);
        }
        self.edit_row = Some(EditRow {
            parent,
            original,
            owner: owner.downgrade(),
            _repaint: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        self.keep_edit_visible(cx);
    }

    pub(crate) fn end_edit(&mut self, cx: &mut Context<Self>) {
        self.edit_row = None;
        cx.notify();
    }

    fn edit_position(&self) -> Option<(usize, usize)> {
        let row = self.edit_row.as_ref()?;
        if let Some(path) = &row.original {
            let key = self.state.key_for_path(path)?;
            return Some((self.state.index_for_key(&key)?, key.len() - 1));
        }
        if row.parent == self.root {
            return Some((0, 0));
        }
        let key = self.state.key_for_path(&row.parent)?;
        Some((self.state.index_for_key(&key)? + 1, key.len()))
    }

    pub(crate) fn keep_edit_visible(&mut self, cx: &mut Context<Self>) {
        if let Some((index, _)) = self.edit_position() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        } else if let Some(row) = self.edit_row.take() {
            let tree = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = row.owner.update(cx, |owner, cx| {
                    if owner.project.as_ref().map(Entity::downgrade).as_ref() == Some(&tree)
                        && owner.tree_edit.as_ref().is_some_and(|edit| {
                            edit.parent == row.parent && edit.original == row.original
                        })
                    {
                        owner.cancel_tree_edit(cx);
                    }
                });
            });
        }
    }

    pub(crate) fn refresh_after_file_operation(
        &mut self,
        parent: PathBuf,
        select: Option<(PathBuf, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.scratches_root.as_ref() == Some(&parent) {
            self.scratch_select_after_refresh = select.map(|(path, _)| path);
            self.refresh_scratches(parent, cx);
            return;
        }
        self.select_after_refresh = select;
        self.refresh([parent], cx);
    }

    fn finish_file_refresh(&mut self, parent: &Path, cx: &mut Context<Self>) {
        let Some((path, expand)) = self
            .select_after_refresh
            .take_if(|(path, _)| path.parent() == Some(parent))
        else {
            return;
        };
        if self.is_ignored(&path, expand) {
            return;
        }
        let Some(key) = self.state.key_for_path(&path) else {
            return;
        };
        self.state.select(key.clone());
        if let Some(index) = self.state.index_for_key(&key) {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        if expand && !self.state.is_expanded(&key) {
            self.toggle_target(&key, cx);
        }
    }

    pub fn set_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.focused = focused;
        cx.notify();
    }
    pub(crate) fn is_ignored(&self, path: &Path, is_dir: bool) -> bool {
        if self.scratches_root.as_deref().is_some_and(|root| {
            path == root || crate::state::scratch::relative(root, path).is_some()
        }) {
            return false;
        }
        self.matcher.as_ref().is_some_and(|matcher| {
            path.strip_prefix(&self.root)
                .is_ok_and(|relative| matcher.is_ignored(relative, is_dir))
        })
    }

    pub(crate) fn ignore_matcher(&self) -> Option<Arc<IgnoreMatcher>> {
        self.matcher.clone()
    }

    pub(crate) fn reveal(
        &mut self,
        path: PathBuf,
        owner: WeakEntity<Foundation>,
        document: DocumentId,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.reveal_generation += 1;
        self.reveal_target = Some(RevealTarget {
            path,
            owner,
            document,
        });
        self.advance_reveal(cx);
        cx.notify();
        self.reveal_generation
    }

    pub(crate) fn cancel_reveal(&mut self, generation: u64) {
        if self.reveal_generation == generation {
            self.reveal_target = None;
        }
    }

    fn advance_reveal(&mut self, cx: &mut Context<Self>) {
        if !self.state.root_loaded() && self.state.root_error().is_none() {
            return;
        }
        let Some(target) = self.reveal_target.take() else {
            return;
        };
        let Ok(relative) = target.path.strip_prefix(&self.root) else {
            return;
        };
        if self
            .matcher
            .as_ref()
            .is_none_or(|matcher| matcher.is_ignored(relative, false))
        {
            return;
        }
        let mut ancestors: Vec<&Path> = relative
            .ancestors()
            .skip(1)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        while let Some(parent) = ancestors.pop() {
            let Some(key) = self.state.key_for_path(&self.root.join(parent)) else {
                return;
            };
            if !self
                .state
                .row_for_key(&key)
                .is_some_and(|entry| entry.is_dir)
            {
                return;
            }
            if !self.state.is_expanded(&key)
                && let Some(request) = self.state.toggle(&key)
            {
                self.load(request, true, cx);
            }
            if !self.state.is_loaded(&key) {
                self.reveal_target = Some(target);
                return;
            }
        }
        if let Some(key) = self.state.key_for_path(&target.path)
            && let Some(index) = self.state.index_for_key(&key)
        {
            self.state.select(key);
            self.scroll.scroll_to_item(index, ScrollStrategy::Top);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_focused(&self) -> bool {
        self.focused
    }

    #[cfg(test)]
    pub(crate) fn label_bounds(&self, key: &[usize]) -> Option<Rect> {
        self.labels.borrow().get(key).copied()
    }

    pub fn activate(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        if key == SCRATCHES_KEY && self.state.has_scratches() {
            self.state.select(key);
            self.toggle_target(SCRATCHES_KEY, cx);
            return;
        }
        let Some(entry) = self.state.row_for_key(&key) else {
            return;
        };
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        if self.is_ignored(&path, is_dir) {
            return;
        }
        self.state.select(key.clone());
        if is_dir {
            if let Some(request) = self.state.toggle(&key) {
                self.load(request, true, cx);
            }
        } else {
            cx.emit(OpenFileRequest(path));
        }
        cx.notify();
    }
    pub fn toggle_target(&mut self, key: &[usize], cx: &mut Context<Self>) {
        if key == SCRATCHES_KEY {
            if self.state.toggle_scratches()
                && let Some(root) = self.scratches_root.clone()
            {
                self.refresh_scratches(root, cx);
            }
            cx.notify();
            return;
        }
        if self
            .state
            .row_for_key(key)
            .is_some_and(|entry| self.is_ignored(&entry.path, entry.is_dir))
        {
            return;
        }
        if let Some(request) = self.state.toggle(key) {
            self.load(request, true, cx);
        }
        cx.notify();
    }

    pub(crate) fn refresh_scratches(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.scratches_root = Some(root.clone());
        let task = cx.background_spawn(async move {
            let files = crate::state::scratch::list_files(&root);
            (root, files)
        });
        self.scratch_listing = Some(cx.spawn(async move |this, cx| {
            let (root, files) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.scratch_listing = None;
                let files = match files {
                    Ok(files) => files,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                    Err(error) => {
                        this.scratch_select_after_refresh = None;
                        eprintln!("tempest-project-tree: could not list scratches: {error}");
                        return;
                    }
                };
                if let Some(remap) = this.state.set_scratches(root, files) {
                    this.remap_rows(&remap);
                }
                if let Some(path) = this.scratch_select_after_refresh.take()
                    && let Some(key) = this.state.key_for_path(&path)
                    && let Some(index) = this.state.index_for_key(&key)
                {
                    this.state.select(key);
                    this.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                }
                this.keep_edit_visible(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn step_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.state.step_selection(forward) {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub(crate) fn show_scratches_for_scene(&mut self, cx: &mut Context<Self>) {
        if !self.state.has_scratches() {
            return;
        }
        if !self.state.is_expanded(SCRATCHES_KEY) {
            self.toggle_target(SCRATCHES_KEY, cx);
        }
        self.scroll
            .scroll_to_item(self.state.len() - 1, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(crate) fn scratches_painted(&self, files: usize) -> bool {
        self.scratch_listing.is_none()
            && self.state.is_expanded(SCRATCHES_KEY)
            && self
                .state
                .index_for_key(SCRATCHES_KEY)
                .is_some_and(|header| {
                    let last = self.state.len() - 1;
                    let labels = self.labels.borrow();
                    last - header == files
                        && labels.contains_key(SCRATCHES_KEY)
                        && self
                            .state
                            .row(last)
                            .is_some_and(|row| labels.contains_key(&row.key))
                })
    }
    pub fn request_context(&mut self, key: NodeKey, pointer: Rect, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self.state.row_for_key(&key) else {
            return false;
        };
        if self.is_ignored(&entry.path, entry.is_dir) {
            return false;
        }
        let Some(label) = self.labels.borrow().get(&key).copied() else {
            return false;
        };
        let request = ContextMenuRequest {
            path: entry.path.clone(),
            folder: entry.is_dir,
            expanded: self.state.is_expanded(&key),
            pointer,
            label,
            key: key.clone(),
        };
        self.context_target = Some(key);
        cx.emit(request);
        cx.notify();
        true
    }
    pub fn request_context_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.state.key_for_path(path) else {
            return false;
        };
        let Some(label) = self.labels.borrow().get(&key).copied() else {
            return false;
        };
        self.request_context(
            key,
            Rect {
                x: label.x + label.width,
                y: label.y,
                ..Rect::default()
            },
            cx,
        )
    }
    pub fn arrange(&mut self, scene: TreeScene, cx: &mut Context<Self>) {
        self.scene = Some(scene);
        self.scene_ready = false;
        self.advance_scene(cx);
    }
    pub fn scroll_to_offset(&mut self, offset: f32, cx: &mut Context<Self>) {
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(length(0.), length(-offset)));
        cx.notify();
    }
    pub(crate) fn set_sveltekit_routes(&mut self, declared: bool, cx: &mut Context<Self>) {
        if self.state.set_sveltekit(declared) {
            self.advance_scene(cx);
            cx.notify();
        }
    }
    pub fn scene_ready(&self) -> bool {
        self.scene_ready
    }
    pub(crate) fn workbench_reveal_ready(&self, path: &Path) -> bool {
        self.focused
            && self.reveal_target.is_none()
            && self.state.selected().is_some_and(|key| {
                self.state
                    .row_for_key(key)
                    .is_some_and(|entry| entry.path == path)
                    && self.labels.borrow().contains_key(key)
            })
    }
    pub fn expand_path(&mut self, relative: &str, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.state.key_for_path(&self.root.join(relative)) else {
            return false;
        };
        if !self.state.is_expanded(&key)
            && let Some(request) = self.state.toggle(&key)
        {
            self.load(request, true, cx);
        }
        self.state.is_loaded(&key)
    }
    fn advance_scene(&mut self, cx: &mut Context<Self>) {
        match self.scene {
            Some(TreeScene::Main) => {
                if !self.expand_path("src", cx) || !self.expand_path("src/session", cx) {
                    return;
                }
                let Some(key) = self
                    .state
                    .key_for_path(&self.root.join("src/session/store.ts"))
                else {
                    return;
                };
                self.state.select(key);
                self.scene_ready = true;
            }
            Some(TreeScene::LongName) => {
                for path in ["src", "src/util"] {
                    if !self.expand_path(path, cx) {
                        return;
                    }
                }
                let Some(key) = self.state.key_for_path(&self.root.join(
                    "src/util/application-configuration-and-session-diagnostics-reference.md",
                )) else {
                    return;
                };
                let Some(index) = self.state.index_for_key(&key) else {
                    return;
                };
                self.state.select(key);
                self.scroll.scroll_to_item(index, ScrollStrategy::Top);
                self.scene_ready = true;
            }
            Some(TreeScene::Stress) => {
                if !self.expand_path("stress", cx) {
                    return;
                }
                self.scroll
                    .scroll_to_item(self.state.len() / 2, ScrollStrategy::Top);
                self.scene_ready = true;
            }
            Some(TreeScene::ReactSource(source)) => {
                if self.expand_path("src", cx)
                    && let Some(key) = self.state.key_for_path(&self.root.join(source))
                {
                    self.state.select(key);
                    self.scene_ready = true;
                }
            }
            None => (),
            Some(TreeScene::Web(file)) => {
                let relative = Path::new(file);
                if let Some(parent) = relative.parent().and_then(Path::to_str)
                    && !parent.is_empty()
                    && !self.expand_path(parent, cx)
                {
                    return;
                }
                let Some(key) = self.state.key_for_path(&self.root.join(relative)) else {
                    return;
                };
                self.state.select(key);
                self.scene_ready = true;
            }
            Some(TreeScene::Frameworks(file)) => {
                let relative = Path::new(file);
                let ancestors: Vec<_> = relative.ancestors().skip(1).collect();
                for ancestor in ancestors.into_iter().rev().filter_map(Path::to_str) {
                    if !ancestor.is_empty() && !self.expand_path(ancestor, cx) {
                        return;
                    }
                }
                let Some(key) = self.state.key_for_path(&self.root.join(relative)) else {
                    return;
                };
                self.state.select(key);
                self.scene_ready = true;
            }
            Some(TreeScene::SvelteKitRoutes) => {
                for path in [
                    "src",
                    "src/routes",
                    "src/routes/(marketing)",
                    "src/routes/(marketing)/about",
                    "src/routes/blog",
                    "src/routes/blog/[slug]",
                ] {
                    if !self.expand_path(path, cx) {
                        return;
                    }
                }
                let path = self.root.join("src/routes/blog/[slug]/+page.svelte");
                if let Some(index) = self
                    .state
                    .key_for_path(&path)
                    .and_then(|key| self.state.index_for_key(&key))
                    && let Some(row) = self.state.row(index)
                    && row.route.is_some()
                {
                    self.state.select(row.key);
                    self.scene_ready = true;
                }
            }
            Some(TreeScene::Python(file)) => {
                let relative = Path::new(file);
                let ancestors: Vec<_> = relative.ancestors().skip(1).collect();
                for ancestor in ancestors.into_iter().rev().filter_map(Path::to_str) {
                    if !ancestor.is_empty() && !self.expand_path(ancestor, cx) {
                        return;
                    }
                }
                if let Some(key) = self.state.key_for_path(&self.root.join(relative)) {
                    self.state.select(key);
                    self.scene_ready = true;
                }
            }
            Some(TreeScene::Rust(file)) => {
                let relative = Path::new(file);
                if let Some(parent) = relative.parent().and_then(Path::to_str)
                    && !parent.is_empty()
                    && !self.expand_path(parent, cx)
                {
                    return;
                }
                let Some(key) = self.state.key_for_path(&self.root.join(relative)) else {
                    return;
                };
                self.state.select(key);
                self.scene_ready = true;
            }
        }
    }
    fn file_icon(path: &Path, a: &ThemeAdapter) -> (&'static str, crate::state::theme::Color) {
        let (icon, tint) = file_glyph(path);
        let c = &a.theme.color;
        let tint = match tint {
            FileTint::TypeScript => c.file_ts,
            FileTint::Tsx => c.file_tsx,
            FileTint::JavaScript => c.file_js,
            FileTint::Json => c.file_json,
            FileTint::Default => c.file_default,
        };
        (icon, tint)
    }

    fn row(&self, index: usize, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let _span = crate::measurement::WorkSpan::new("tree.rows.build");
        let Some(row) = self.state.row(index) else {
            return div().into_any_element();
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let key = row.key.clone();
        let selected = self.state.selected() == Some(key.as_slice());
        let outlined = self.context_target.as_ref() == Some(&key);
        let right_key = key.clone();
        let (icon, tint) = if row.entry.is_dir {
            (
                if row.expanded {
                    "icons/folder-open.svg"
                } else {
                    "icons/folder.svg"
                },
                c.folder,
            )
        } else {
            Self::file_icon(&row.entry.path, a)
        };
        let mut chevron = div()
            .w(length(s.metric.tree_chevron_box))
            .h(length(s.metric.tree_row_height))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center();
        if row.pending {
            let spinner = svg()
                .path("icons/loader-circle.svg")
                .size(length(s.metric.icon_sm))
                .text_color(color(c.text_muted))
                .with_animation(
                    ("tree-spinner", index),
                    Animation::new(Duration::from_millis(s.motion.spinner_period_ms as u64))
                        .repeat(),
                    |icon, progress| icon.with_transformation(rotation(progress)),
                );
            chevron = chevron.child(spinner);
        } else if row.entry.is_dir {
            chevron = chevron.child(
                svg()
                    .path(if row.expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(length(s.metric.icon_sm))
                    .text_color(color(c.text_muted)),
            );
        }
        let element = div()
            .h(length(s.metric.tree_row_height))
            .px(length(s.space.step_1_5))
            .child(
                div()
                    .id(("tree-row", index))
                    .debug_selector(move || format!("tree-row-{index}"))
                    .h(length(s.metric.tree_row_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .pl(length(
                        s.space.step_1_5 + row.depth as f32 * s.metric.tree_indent,
                    ))
                    .pr(length(s.space.step_1_5))
                    .rounded(length(s.radius.sm))
                    .when(selected, |el| {
                        el.bg(color(if self.focused {
                            c.fill_selected
                        } else {
                            c.fill_selected_inactive
                        }))
                    })
                    .when(!selected, |el| {
                        el.hover(|style| style.bg(color(c.fill_hover)))
                    })
                    .when(outlined, |el| {
                        el.child(
                            div()
                                .absolute()
                                .inset(length(s.border.hairline))
                                .rounded(length(s.radius.sm))
                                .border(length(s.border.hairline))
                                .border_color(color(c.border_strong)),
                        )
                    })
                    .relative()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.request_context(
                                right_key.clone(),
                                Rect {
                                    x: event.position.x.into(),
                                    y: event.position.y.into(),
                                    ..Rect::default()
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if event.modifiers.control {
                                this.request_context(
                                    key.clone(),
                                    Rect {
                                        x: event.position.x.into(),
                                        y: event.position.y.into(),
                                        ..Rect::default()
                                    },
                                    cx,
                                );
                                cx.stop_propagation();
                            } else {
                                this.activate(key.clone(), cx);
                            }
                        }),
                    )
                    .child(chevron)
                    .child(
                        div()
                            .ml(length(s.space.step_1))
                            .flex()
                            .items_center()
                            .gap(length(s.space.step_1_5))
                            .min_w(length(s.space.step_0))
                            .flex_1()
                            .child(
                                svg()
                                    .path(icon)
                                    .size(length(s.metric.icon_md))
                                    .flex_shrink_0()
                                    .text_color(color(tint)),
                            )
                            .child(self.label(row.key, row.entry.name.to_string_lossy(), a))
                            .children(row.route.map(|route| {
                                div()
                                    .flex_shrink_0()
                                    .text_color(color(c.text_muted))
                                    .child(SharedString::from(route))
                            })),
                    ),
            )
            .into_any_element();
        crate::measurement::profiled(
            element,
            ["tree.row.layout", "tree.row.prepaint", "tree.row.paint"],
        )
    }

    fn label(
        &self,
        key: NodeKey,
        name: std::borrow::Cow<'_, str>,
        a: &ThemeAdapter,
    ) -> impl IntoElement {
        let cached = self
            .row_text
            .borrow_mut()
            .entry(key.clone())
            .or_default()
            .clone();
        {
            let mut cached = cached.borrow_mut();
            cached.last_frame = self.frame;
            if cached.text.as_ref() != name.as_ref() {
                cached.text = name.into_owned().into();
                cached.key = None;
            }
        }
        let labels = self.labels.clone();
        div()
            .min_w(length(a.scales.space.step_0))
            .flex_1()
            .h(length(a.scales.typography.ui_md.line))
            .text_ellipsis()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let _span = crate::measurement::WorkSpan::new("tree.label.prepaint");
                        let mut cached = cached.borrow_mut();
                        let cache_key = (
                            bounds.size.width,
                            window.text_style(),
                            window.rem_size(),
                            window.scale_factor(),
                        );
                        if cached.key.as_ref() != Some(&cache_key) {
                            let _span = crate::measurement::WorkSpan::new("tree.label.measure");
                            let (id, layout) = cached.text.request_layout(None, None, window, cx);
                            window.compute_layout(
                                id,
                                size(
                                    AvailableSpace::Definite(bounds.size.width),
                                    AvailableSpace::MinContent,
                                ),
                                cx,
                            );
                            cached.size = window.layout_bounds(id).size;
                            cached.layout = layout;
                            cached.key = Some(cache_key);
                            #[cfg(test)]
                            {
                                cached.layouts += 1;
                            }
                        }
                        let text_bounds = Bounds::new(bounds.origin, cached.size);
                        let mut text = cached.text.clone();
                        let mut layout = cached.layout.clone();
                        text.prepaint(None, None, text_bounds, &mut layout, window, cx);
                        labels.borrow_mut().insert(
                            key,
                            Rect {
                                x: text_bounds.origin.x.into(),
                                y: text_bounds.origin.y.into(),
                                width: text_bounds.size.width.into(),
                                height: text_bounds.size.height.into(),
                            },
                        );
                        (text, layout)
                    },
                    |bounds, (mut text, mut layout), window, cx| {
                        let _span = crate::measurement::WorkSpan::new("tree.label.paint");
                        text.paint(None, None, bounds, &mut layout, &mut (), window, cx);
                    },
                )
                .size_full(),
            )
    }
}
impl Render for ProjectTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame += 1;
        // Keep just the current/previous viewport and the list's measurement row.
        self.row_text
            .get_mut()
            .retain(|_, text| text.borrow().last_frame + 1 >= self.frame);
        self.labels.borrow_mut().clear();
        if self.state.root_loaded() {
            crate::measurement::root_rows();
        }
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let edit =
            self.edit_row
                .as_ref()
                .zip(self.edit_position())
                .and_then(|(row, (index, depth))| {
                    let owner = row.owner.upgrade()?;
                    let view = owner.read(cx);
                    let edit = view.tree_edit.as_ref()?;
                    let glyph = if edit.is_folder {
                        ("icons/folder.svg", c.folder)
                    } else {
                        let name = view.line_input.as_ref()?.text();
                        Self::file_icon(Path::new(&name), a)
                    };
                    Some(EditLayout {
                        index,
                        depth,
                        insert: row.original.is_none(),
                        error: edit.error.clone(),
                        glyph,
                        owner,
                    })
                });
        let extra_rows = edit.as_ref().map_or(0, |edit| {
            usize::from(edit.insert) + usize::from(edit.error.is_some())
        });
        let element = div()
            .size_full()
            .flex()
            .flex_col()
            .min_h(length(s.space.step_0))
            .when_some(self.state.root_error().map(str::to_owned), |el, error| {
                el.child(
                    div()
                        .p(length(s.space.step_3))
                        .text_color(color(c.text_secondary))
                        .child(error),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(length(s.space.step_0))
                    .child(
                        uniform_list(
                            "project-tree-list",
                            self.state.len() + extra_rows,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                let a = cx.global::<ThemeAdapter>();
                                range
                                    .map(|i| {
                                        if let Some(edit) = &edit {
                                            if i == edit.index {
                                                return crate::file_ops::edit_row(
                                                    edit.owner.clone(),
                                                    edit.depth,
                                                    edit.glyph.0,
                                                    color(edit.glyph.1),
                                                    edit.error.is_some(),
                                                    a,
                                                );
                                            }
                                            if i == edit.index + 1
                                                && let Some(error) = &edit.error
                                            {
                                                return crate::file_ops::edit_error(
                                                    error.clone(),
                                                    edit.depth,
                                                    &edit.owner.read(cx).tooltips,
                                                    a,
                                                );
                                            }
                                            if i > edit.index {
                                                return this.row(i - extra_rows, a, cx);
                                            }
                                        }
                                        this.row(i, a, cx)
                                    })
                                    .collect()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(
                        Scrollbar::vertical(&self.scroll)
                            .mode(ScrollbarMode::Always)
                            .styles(|style| {
                                style
                                    .track(|style| {
                                        style
                                            .width(length(s.metric.scrollbar_width))
                                            .bg(no_fill())
                                            .border_color(no_fill())
                                    })
                                    .thumb(|style| {
                                        style
                                            .width(length(
                                                s.metric.scrollbar_width - s.metric.scrollbar_inset,
                                            ))
                                            .inset(length(s.metric.scrollbar_inset))
                                            .radius(length(s.radius.full))
                                            .bg(color(c.scrollbar_thumb))
                                    })
                                    .thumb_hover(|style| style.bg(color(c.scrollbar_thumb_hover)))
                                    .thumb_active(|style| style.bg(color(c.scrollbar_thumb_hover)))
                            }),
                    ),
            );
        crate::measurement::profiled(element, ["tree.layout", "tree.prepaint", "tree.paint"])
    }
}

#[cfg(test)]
mod tests {
    use super::{ProjectTree, ThemeAdapter, length};
    use crate::{foundation::Foundation, state::theme::Appearance};
    use gpui::{TestAppContext, VisualTestContext, size};

    #[gpui::test]
    fn watcher_readiness_reconciles_changes_after_the_initial_listing(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let _measurements = crate::measurement::tests::SessionGuard::new();
        let tree = cx.update(|app| {
            use gpui::AppContext;
            app.new(|cx| ProjectTree::new(fixture.path().into(), cx))
        });
        cx.run_until_parked();
        let new = fixture.path().join("new.ts");
        std::fs::write(&new, "").unwrap();
        tree.update(cx, |tree, cx| {
            assert!(tree.state.root_loaded());
            assert!(tree.state.key_for_path(&new).is_none());
            tree.handle_watch_event(Ok(super::ProjectEvent::Changes(Vec::new())), cx);
        });
        cx.run_until_parked();
        tree.read_with(cx, |tree, _| {
            assert!(tree.state.key_for_path(&new).is_some())
        });
        assert_eq!(
            crate::measurement::record(|m| (m.listings_requested, m.listings.len())),
            Some((1, 1))
        );
    }

    #[gpui::test]
    fn superseded_branch_load_does_not_record_a_listing(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let branch = fixture.path().join("branch");
        let file = branch.join("file.ts");
        std::fs::create_dir(&branch).unwrap();
        std::fs::write(&file, "").unwrap();
        let _measurements = crate::measurement::tests::SessionGuard::new();
        let tree = cx.update(|app| {
            use gpui::AppContext;
            app.new(|cx| ProjectTree::new(fixture.path().into(), cx))
        });
        cx.run_until_parked();
        tree.update(cx, |tree, cx| {
            let key = tree.state.key_for_path(&branch).unwrap();
            tree.toggle_target(&key, cx);
            assert!(tree.state.listing(&branch).is_none());
            // Use the readiness relist directly so both requests are issued
            // before either background result can be applied.
            let paths = tree.state.tracked_directories();
            assert!(paths.contains(&branch));
            tree.refresh(paths, cx);
        });
        cx.run_until_parked();
        tree.read_with(cx, |tree, _| {
            assert!(tree.state.key_for_path(&file).is_some());
        });
        assert_eq!(
            crate::measurement::record(|m| (m.listings_requested, m.listings.len())),
            Some((2, 1)),
            "superseded branch load recorded a listing"
        );
    }

    #[gpui::test]
    fn watcher_readiness_reloads_ignore_rules_before_relisting(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let file = fixture.path().join("hidden.ts");
        std::fs::write(&file, "").unwrap();
        let tree = cx.update(|app| {
            use gpui::AppContext;
            app.new(|cx| ProjectTree::new(fixture.path().into(), cx))
        });
        cx.run_until_parked();
        std::fs::write(fixture.path().join(".gitignore"), "hidden.ts\n").unwrap();
        tree.update(cx, |tree, cx| {
            assert!(tree.matcher.is_some());
            assert!(tree.state.key_for_path(&file).is_some());
            tree.handle_watch_event(Ok(super::ProjectEvent::Changes(Vec::new())), cx);
        });
        cx.run_until_parked();
        tree.read_with(cx, |tree, _| {
            assert!(
                tree.state.key_for_path(&file).is_none(),
                "readiness relisted using the old ignore rules"
            );
        });
    }

    #[gpui::test]
    fn an_ignored_row_cannot_be_activated_before_pruning(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let hidden = fixture.path().join("hidden");
        std::fs::create_dir(&hidden).unwrap();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(fixture.path().into(), cx);
            shell
        });
        let shell = window.root(cx).unwrap();
        cx.run_until_parked();
        std::fs::write(fixture.path().join(".gitignore"), "hidden/\n").unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.project.as_ref().unwrap().update(cx, |tree, cx| {
                    let key = tree.state.key_for_path(&hidden).unwrap();
                    tree.state.select(key.clone());
                    tree.matcher = Some(super::Arc::new(
                        super::IgnoreMatcher::new(&tree.root, false).unwrap(),
                    ));
                    tree.activate(key.clone(), cx);
                    assert!(!tree.state.is_expanded(&key));
                    assert!(!tree.request_context_path(&hidden, cx));
                });
                shell.start_tree_edit(crate::state::actions::ActionId::NewFile, None, window, cx);
                assert!(shell.tree_edit.is_none());
            });
        });
    }

    #[gpui::test]
    fn tree_label_includes_padding_and_chevron_gap(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(fixture.path().join("a.ts"), "").unwrap();
        cx.update(|app| app.set_global(ThemeAdapter::new(Appearance::Dark)));
        let window = cx.add_window(|_, cx| ProjectTree::new(fixture.path().into(), cx));
        let tree = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let row = visual.debug_bounds("tree-row-0").unwrap();
        let label = tree.read_with(&visual, |tree, _| tree.labels.borrow()[&vec![0]]);
        assert_eq!(label.x - f32::from(row.origin.x), 48.);
    }
    #[gpui::test]
    fn label_width_changes_recompute_unicode_ellipsis(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        let name = "tiếng-việt-đường-dẫn-very-long-file-name.ts";
        std::fs::write(fixture.path().join(name), "").unwrap();
        cx.update(|app| app.set_global(ThemeAdapter::new(Appearance::Dark)));
        let window = cx.add_window(|_, cx| ProjectTree::new(fixture.path().into(), cx));
        let tree = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.simulate_resize(size(length(800.), length(300.)));
        visual.run_until_parked();
        let cached = tree.read_with(&visual, |tree, _| tree.row_text.borrow()[&vec![0]].clone());
        assert_eq!(cached.borrow().layout.text(), name);
        let before = cached.borrow().layouts;
        visual.simulate_resize(size(length(160.), length(300.)));
        visual.run_until_parked();
        let text = cached.borrow().layout.text();
        assert!(cached.borrow().layouts > before);
        assert!(text.ends_with('…'), "{text}");
        assert!(
            text.starts_with("tiếng"),
            "Unicode prefix remains intact: {text}"
        );
        assert!(cached.borrow().size.width <= length(160.));
        visual.simulate_resize(size(length(800.), length(300.)));
        visual.run_until_parked();
        assert_eq!(
            cached.borrow().layout.text(),
            name,
            "widening restores the entire label"
        );
    }

    #[gpui::test]
    fn scrolling_reuses_visible_label_layouts_and_retires_offscreen_rows(cx: &mut TestAppContext) {
        let fixture = tempfile::tempdir().unwrap();
        for index in 0..200 {
            std::fs::write(
                fixture
                    .path()
                    .join(format!("{index:03}-tiếng-việt-long-file-name.ts")),
                "",
            )
            .unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
        });
        let window = cx.add_window(|window, cx| {
            let mut shell = Foundation::new(window, cx);
            shell.open_project(fixture.path().into(), cx);
            shell
        });
        cx.run_until_parked();
        let owner = window.root(cx).unwrap();
        let tree = owner.read_with(cx, |owner, _| owner.project.clone().unwrap());
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(size(length(800.), length(480.)));
        visual.run_until_parked();
        let cached = tree.read_with(&visual, |tree, _| {
            tree.row_text.borrow().get(&vec![2]).unwrap().clone()
        });
        let before = cached.borrow().layouts;
        let label = tree.read_with(&visual, |tree, _| tree.labels.borrow()[&vec![2]]);
        visual.update(|_, app| tree.update(app, |tree, cx| tree.scroll_to_offset(12., cx)));
        visual.run_until_parked();
        assert_eq!(
            cached.borrow().layouts,
            before,
            "moving a visible label must not reshape it"
        );
        let moved = tree.read_with(&visual, |tree, _| tree.labels.borrow()[&vec![2]]);
        assert_eq!(moved.y, label.y - 12.);
        assert_eq!(moved.width, label.width);

        // Text ink changes with appearance; a stale layout would paint the old colour.
        visual.update(|_, app| {
            app.set_global(ThemeAdapter::new(Appearance::Light));
            app.refresh_windows();
        });
        visual.run_until_parked();
        assert!(
            cached.borrow().layouts > before,
            "appearance must invalidate the label"
        );
        let after_theme = cached.borrow().layouts;
        visual.simulate_resize(size(length(800.), length(300.)));
        visual.run_until_parked();
        assert_eq!(
            cached.borrow().layouts,
            after_theme,
            "height alone leaves label widths unchanged"
        );
        visual.update(|window, _| window.set_rem_size(length(20.)));
        visual.update(|_, app| tree.update(app, |_, cx| cx.notify()));
        visual.run_until_parked();
        assert!(
            cached.borrow().layouts > after_theme,
            "rem changes invalidate text metrics"
        );

        let row_height =
            visual.update(|_, app| app.global::<ThemeAdapter>().scales.metric.tree_row_height);
        for index in (20..180).step_by(20) {
            visual.update(|_, app| {
                tree.update(app, |tree, cx| {
                    tree.scroll_to_offset(index as f32 * row_height, cx)
                })
            });
            visual.run_until_parked();
            tree.read_with(&visual, |tree, _| {
                let visible = tree.labels.borrow().len();
                assert!(
                    tree.row_text.borrow().len() <= (480. / row_height).ceil() as usize * 2 + 2
                );
                assert!(visible <= (300. / row_height).ceil() as usize + 1);
                assert!(!tree.labels.borrow().contains_key(&vec![2]));
            });
        }
    }
}
