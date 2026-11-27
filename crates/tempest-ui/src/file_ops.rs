//! Inline project tree editing and coordination of disk operations with open tabs.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        dialog::{Button, Choice, Dialog, Kind},
        documents::DocumentId,
        file_ops::{self, EditKind},
        focus::FocusRegion,
        measurement::Target,
    },
    theme_adapter::{ThemeAdapter, color, length},
    tree::{ContextMenuRequest, ProjectTree},
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};
use tempest_project::{DocumentKey, FileState, editorconfig::EditorConfig};

pub(crate) struct InlineEdit {
    kind: EditKind,
    pub parent: PathBuf,
    pub original: Option<PathBuf>,
    pub error: Option<SharedString>,
    pub is_folder: bool,
    pub bounds: Option<Bounds<Pixels>>,
    scroll: Cell<f32>,
}

pub(crate) struct PendingTrash {
    path: PathBuf,
    canonical: PathBuf,
    identity: TrashIdentity,
}

#[derive(PartialEq, Eq)]
struct TrashIdentity {
    kind: fs::FileType,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl TrashIdentity {
    fn at(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let item = fs::symlink_metadata(path)?;
        Ok(Self {
            kind: item.file_type(),
            #[cfg(unix)]
            device: item.dev(),
            #[cfg(unix)]
            inode: item.ino(),
        })
    }
}

fn checked_project_item(root: Option<&Path>, path: &Path) -> io::Result<PathBuf> {
    let root = root.ok_or_else(|| io::Error::other("Project folder is unavailable"))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("The item has no parent folder"))?
        .canonicalize()?;
    if !parent.starts_with(root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The item's parent is outside the project folder",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("The item has no name"))?;
    Ok(parent.join(name))
}

type DeferredOpen = Box<dyn FnOnce(&mut Foundation, &mut Context<Foundation>)>;

pub(crate) struct RenameDestination {
    path: PathBuf,
    canonical: Option<PathBuf>,
    opens: Vec<DeferredOpen>,
}

const TRASH_BUTTON: &str = "Move to Trash and discard";
type ReopenedFile = Result<(FileState, EditorConfig, bool), String>;

fn edit_padding(depth: usize, a: &ThemeAdapter) -> Pixels {
    let s = &a.scales;
    length(s.space.step_3 + depth as f32 * s.metric.tree_indent + s.metric.tree_chevron_box)
}

pub(crate) fn edit_row(
    owner: Entity<Foundation>,
    depth: usize,
    icon: &'static str,
    tint: Hsla,
    invalid: bool,
    a: &ThemeAdapter,
) -> AnyElement {
    let s = &a.scales;
    let c = &a.theme.color;
    div()
        .id("tree-name-row")
        .debug_selector(|| "tree-name-row".into())
        .h(length(s.metric.tree_row_height))
        .w_full()
        .flex()
        .items_center()
        .gap(length(s.space.step_1_5))
        .pl(edit_padding(depth, a) + length(s.space.step_1))
        .pr(length(s.space.step_3))
        .child(
            svg()
                .path(icon)
                .size(length(s.metric.icon_md))
                .flex_shrink_0()
                .text_color(tint),
        )
        .child(
            div()
                .flex_1()
                .min_w(length(s.space.step_0))
                .h(length(s.metric.tree_row_height - s.space.step_0_5))
                .bg(color(c.surface_editor))
                .border(length(s.border.hairline))
                .border_color(color(if invalid { c.diag_error } else { c.focus_ring }))
                .rounded(length(s.radius.sm))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let focus = owner.read(cx).focus_handle.clone();
                            let bounds = owner.update(cx, |view, cx| {
                                let (Some(input), Some(edit)) = (&view.line_input, &view.tree_edit)
                                else {
                                    return None;
                                };
                                let text_bounds = crate::popup::paint_query(
                                    view,
                                    crate::popup::QueryPaint {
                                        input,
                                        placeholder: "Name",
                                        scroll: &edit.scroll,
                                        target: Target::LineInput {
                                            session: view.tree_edit_generation,
                                            revision: input.revision,
                                            generation: view.input.composition_generation,
                                        },
                                    },
                                    bounds,
                                    window,
                                    cx,
                                );
                                view.input.line_bounds = Some(text_bounds);
                                view.tree_edit.as_mut().unwrap().bounds = Some(bounds);
                                Some(text_bounds)
                            });
                            if let Some(bounds) = bounds {
                                window.handle_input(
                                    &focus,
                                    ElementInputHandler::new(bounds, owner.clone()),
                                    cx,
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .into_any_element()
}

const COLLISION_LABEL: &str = "Name already exists";

pub(crate) fn edit_error(
    error: SharedString,
    depth: usize,
    tooltips: &crate::tooltip::TooltipHost,
    a: &ThemeAdapter,
) -> AnyElement {
    let s = &a.scales;
    let label = if error.as_ref() == file_ops::NAME_COLLISION {
        SharedString::new_static(COLLISION_LABEL)
    } else {
        error.clone()
    };
    let message = div()
        .id("tree-name-error")
        .debug_selector(|| "tree-name-error".into())
        .w_full()
        .px(length(s.space.step_1_5))
        .rounded(length(s.radius.sm))
        .bg(color(a.theme.color.surface_overlay))
        .text_size(length(s.typography.ui_sm.size))
        .line_height(length(s.typography.ui_sm.line))
        .text_color(color(a.theme.color.diag_error))
        .truncate()
        .child(label);
    let message = tooltips.anchor(
        "tree-name-error",
        crate::state::tooltip::Content::Text(error.to_string()),
        message,
        a,
    );
    div()
        .h(length(s.metric.tree_row_height))
        .pl(edit_padding(depth, a))
        .pr(length(s.space.step_3))
        .flex()
        .items_center()
        .child(message)
        .into_any_element()
}

impl Foundation {
    pub(crate) fn start_tree_edit(
        &mut self,
        id: ActionId,
        target: Option<ContextMenuRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(root), Some(tree)) = (self.project_root.clone(), self.project.clone()) else {
            return;
        };
        if self.file_operation || (id == ActionId::NewFile && self.project_switch_waiting) {
            return;
        }
        let kind = match id {
            ActionId::NewFile => EditKind::NewFile,
            ActionId::NewFolder => EditKind::NewFolder,
            ActionId::Rename => EditKind::Rename,
            _ => return,
        };
        let project_tree = tree.read(cx);
        let source = target
            .as_ref()
            .map(|target| (target.path.as_path(), target.folder))
            .or_else(|| {
                let state = &project_tree.state;
                let entry = state.row_for_key(state.selected()?)?;
                Some((entry.path.as_path(), entry.is_dir))
            });
        if source.is_some_and(|(path, is_dir)| project_tree.is_ignored(path, is_dir)) {
            return;
        }
        let is_folder = kind == EditKind::NewFolder
            || (kind == EditKind::Rename && target.as_ref().is_some_and(|target| target.folder));
        let original = if kind == EditKind::Rename {
            let Some(target) = target.as_ref() else {
                return;
            };
            Some(target.path.clone())
        } else {
            None
        };
        let parent = if let Some(target) = target {
            if kind != EditKind::Rename && target.folder {
                target.path
            } else {
                target.path.parent().unwrap_or(&root).to_owned()
            }
        } else {
            let state = &tree.read(cx).state;
            state
                .selected()
                .and_then(|key| state.row_for_key(key))
                .map_or(root, |entry| {
                    if entry.is_dir {
                        entry.path.clone()
                    } else {
                        entry.path.parent().unwrap().to_owned()
                    }
                })
        };
        self.commit_composition();
        if !self.dock.showing(crate::state::dock::ToolWindowId::Project) {
            self.toggle_project(window, cx);
        }
        self.focus_region(FocusRegion::Tree, window, cx);
        self.open_line_input(window, cx);
        if let Some(name) = original.as_deref().and_then(Path::file_name) {
            let name = name.to_string_lossy();
            let range = file_ops::stem_selection(&name);
            let input = self.line_input.as_mut().unwrap();
            input.buffer = tempest_text::Buffer::new(&name);
            input.selections = tempest_text::SelectionSet {
                selections: vec![tempest_text::Selection {
                    anchor: range.start,
                    head: range.end,
                }],
            };
        }
        self.tree_edit_generation += 1;
        self.tree_edit = Some(InlineEdit {
            kind,
            parent: parent.clone(),
            original: original.clone(),
            error: None,
            is_folder,
            bounds: None,
            scroll: Cell::new(0.),
        });
        let owner = cx.entity();
        tree.update(cx, |tree, cx| tree.begin_edit(parent, original, owner, cx));
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn keep_tree_edit_visible(&mut self, cx: &mut Context<Self>) {
        if let Some(tree) = &self.project {
            tree.update(cx, |tree, cx| tree.keep_edit_visible(cx));
        }
    }

    pub(crate) fn cancel_tree_edit(&mut self, cx: &mut Context<Self>) {
        if self.tree_edit.take().is_some() {
            self.close_line_input(cx);
            if let Some(tree) = &self.project {
                tree.update(cx, |tree, cx| tree.end_edit(cx));
            }
            cx.notify();
        }
    }

    pub(crate) fn submit_tree_edit(&mut self, click_away: bool, cx: &mut Context<Self>) {
        self.commit_composition();
        let (Some(edit), Some(input), Some(tree)) = (
            self.tree_edit.as_ref(),
            self.line_input.as_ref(),
            self.project.clone(),
        ) else {
            return;
        };
        let text = input.text();
        let kind = edit.kind;
        let parent = edit.parent.clone();
        let original = edit.original.clone();
        if tree.read(cx).is_ignored(&parent, true)
            || original
                .as_ref()
                .is_some_and(|path| tree.read(cx).is_ignored(path, edit.is_folder))
        {
            self.cancel_tree_edit(cx);
            return;
        }
        let generation = self.tree_edit_generation;
        if click_away {
            self.cancel_tree_edit(cx);
        }
        let validation_parent = parent.clone();
        let validation_original = original.clone();
        let validation_text = text.clone();
        let task = cx.background_executor().spawn(async move {
            let entries =
                tempest_project::list_dir(&validation_parent).map_err(|e| e.to_string())?;
            file_ops::validate_name(
                &validation_text,
                validation_original.as_deref().and_then(Path::file_name),
                &entries,
                file_ops::case_insensitive(&validation_parent),
            )
            .map(|name| name.map(str::to_owned))
            .map_err(str::to_owned)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref() != Some(&tree)
                    || (!click_away
                        && (this.tree_edit_generation != generation
                            || this.tree_edit.is_none()
                            || this
                                .line_input
                                .as_ref()
                                .is_none_or(|input| input.text() != text)))
                {
                    return;
                }
                match result {
                    Ok(Some(name)) => {
                        if !click_away {
                            this.cancel_tree_edit(cx);
                        }
                        let target = parent.join(name);
                        if let Some(original) = original {
                            this.prepare_rename(original, target, cx);
                        } else {
                            this.create_tree_item(target, kind == EditKind::NewFolder, cx);
                        }
                    }
                    Ok(None) if !click_away => this.cancel_tree_edit(cx),
                    Err(error) if !click_away => {
                        this.tree_edit.as_mut().unwrap().error = Some(error.into());
                        this.keep_tree_edit_visible(cx);
                    }
                    _ => (),
                }
            });
        })
        .detach();
    }

    fn create_tree_item(&mut self, path: PathBuf, folder: bool, cx: &mut Context<Self>) {
        if self.file_operation {
            return;
        }
        self.file_operation = true;
        let root = self.canonical_file_operation_root.clone();
        let task = cx.background_executor().spawn(async move {
            let result = checked_project_item(root.as_deref(), &path)
                .and_then(|item| file_ops::create(&item, folder));
            (path, result)
        });
        cx.spawn(async move |this, cx| {
            let (path, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.file_operation = false;
                match result {
                    Ok(()) => {
                        this.refresh_file_parent(&path, Some((path.clone(), folder)), cx);
                        if !folder {
                            this.open_document(path, cx);
                        }
                    }
                    Err(error) => {
                        this.file_operation_notice("Could not create item", error.to_string(), cx)
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn rename_destination_reserved(&self, path: &Path) -> bool {
        self.rename_destination.as_ref().is_some_and(|destination| {
            path.starts_with(&destination.path)
                || destination.canonical.as_ref().is_some_and(|canonical| {
                    path.starts_with(canonical)
                        || path
                            .canonicalize()
                            .is_ok_and(|path| path.starts_with(canonical))
                })
        })
    }

    pub(crate) fn open_after_rename(
        &mut self,
        open: impl FnOnce(&mut Foundation, &mut Context<Foundation>) + 'static,
    ) {
        self.rename_destination
            .as_mut()
            .expect("rename in flight")
            .opens
            .push(Box::new(open));
    }

    fn release_rename_destination(&mut self, cx: &mut Context<Self>) {
        if let Some(destination) = self.rename_destination.take() {
            for open in destination.opens {
                open(self, cx);
            }
        }
    }

    fn prepare_rename(&mut self, old: PathBuf, new: PathBuf, cx: &mut Context<Self>) {
        if self.file_operation {
            return;
        }
        self.file_operation = true;
        self.rename_destination = Some(RenameDestination {
            path: new.clone(),
            canonical: None,
            opens: Vec::new(),
        });
        let path = old.clone();
        let task = cx
            .background_executor()
            .spawn(async move { fs::canonicalize(path.parent().expect("tree item has a parent")) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(parent) => this.rename_tree_item(old, new, parent, cx),
                Err(error) => {
                    this.file_operation = false;
                    this.release_rename_destination(cx);
                    this.file_operation_notice("Could not rename item", error.to_string(), cx);
                }
            });
        })
        .detach();
    }

    fn rename_tree_item(
        &mut self,
        old: PathBuf,
        new: PathBuf,
        parent: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let canonical_old = parent.join(old.file_name().unwrap());
        let canonical_new = parent.join(new.file_name().unwrap());
        if let Some(destination) = &mut self.rename_destination {
            destination.canonical = Some(canonical_new.clone());
        }
        let ids = match self.prepare_file_operation(&old, &canonical_old, cx) {
            Ok(ids) => ids,
            Err(error) => {
                self.file_operation = false;
                self.release_rename_destination(cx);
                self.file_operation_notice("Could not rename item", error, cx);
                return;
            }
        };
        let targets: Vec<_> = ids
            .iter()
            .filter_map(|&id| {
                let doc = self.documents.get(id)?;
                let path =
                    file_ops::renamed_path(doc.key()?.path(), &canonical_old, &canonical_new)?;
                Some((id, path))
            })
            .collect();
        if self.documents.tabs.iter().any(|doc| {
            !doc.is_diff()
                && (doc.path.starts_with(&new) || doc.path.starts_with(&canonical_new))
                && !ids.contains(&doc.id)
        }) {
            self.file_operation = false;
            self.release_rename_destination(cx);
            self.file_operation_notice(
                "Could not rename item",
                "The destination is already open".into(),
                cx,
            );
            return;
        }
        let locked = self.lock_files(&ids);
        let keys: Vec<_> = self
            .documents
            .recent
            .keys()
            .chain(self.history.keys())
            .filter(|key| key.path().starts_with(&canonical_old))
            .cloned()
            .collect();
        let root = self.project_root.clone();
        let mutation_root = self.canonical_file_operation_root.clone();
        #[cfg(test)]
        let after_rename = self.test_after_rename.take();
        #[cfg(test)]
        let gate = self.test_rename_gate.take();
        let task = cx.background_executor().spawn(async move {
            let baseline = locked
                .iter()
                .map(|(id, disk)| {
                    let path = disk.key().path();
                    let changed = || {
                        format!(
                            "{} changed on disk. Reload or save it first.",
                            path.display()
                        )
                    };
                    let limit = crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes;
                    let before = tempest_project::open_file_with_limit(path, limit)
                        .map_err(|_| changed())?;
                    if before.disk.known_mtime() != disk.known_mtime()
                        || fs::metadata(path).and_then(|m| m.modified()).ok()
                            != Some(disk.known_mtime())
                    {
                        return Err(changed());
                    }
                    Ok((*id, before))
                })
                .collect::<Result<HashMap<_, _>, _>>();
            let result = async {
                let mut baseline = baseline?;
                let source = checked_project_item(mutation_root.as_deref(), &old)
                    .map_err(|error| error.to_string())?;
                let destination = checked_project_item(mutation_root.as_deref(), &new)
                    .map_err(|error| error.to_string())?;
                if source != canonical_old || destination != canonical_new {
                    return Err("The rename parent changed while preparing the operation".into());
                }
                file_ops::exclusive_rename(&source, &destination).map_err(|e| e.to_string())?;
                #[cfg(test)]
                if let Some(after_rename) = after_rename {
                    after_rename(&new);
                }
                #[cfg(test)]
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                let aliases: HashMap<_, _> = keys
                    .into_iter()
                    .filter_map(|key| {
                        let new = file_ops::rekey(&key, &canonical_old, &canonical_new)?;
                        Some((key, new))
                    })
                    .collect();
                let reopened = targets
                    .into_iter()
                    .map(|(id, path)| {
                        let result =
                            crate::document_view::read_document(path.clone(), root.clone())
                                .map(|(opened, config)| {
                                    let before = baseline.remove(&id).expect("rename baseline");
                                    let changed = before.disk.known_mtime()
                                        != opened.disk.known_mtime()
                                        || before.size_bytes != opened.size_bytes
                                        || before.buffer.serialize() != opened.buffer.serialize();
                                    (opened.disk, config, changed)
                                })
                                .map_err(|error| format!("{}: {error}", path.display()));
                        (id, result)
                    })
                    .collect::<Vec<_>>();
                Ok((aliases, reopened, canonical_old, canonical_new))
            }
            .await;
            (locked, new, result)
        });
        cx.spawn(async move |this, cx| {
            let (locked, new, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.file_operation = false;
                this.restore_locked_files(locked);
                match result {
                    Ok((aliases, reopened, old, target)) => {
                        this.documents.breakpoints.rekey(&old, &target);
                        this.finish_rename(aliases, reopened, cx);
                        this.refresh_file_parent(&new, Some((new.clone(), false)), cx);
                        this.release_rename_destination(cx);
                        this.navigation.invalidate();
                    }
                    Err(error) => {
                        this.release_rename_destination(cx);
                        this.file_operation_notice("Could not rename item", error, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn finish_rename(
        &mut self,
        mut aliases: HashMap<DocumentKey, DocumentKey>,
        reopened: Vec<(DocumentId, ReopenedFile)>,
        cx: &mut Context<Self>,
    ) {
        self.sync_navigation_history();
        let mut errors = Vec::new();
        let mut conflict = None;
        self.rename_conflicts
            .retain(|id| self.documents.get(*id).is_some());
        for (id, result) in reopened {
            let (disk, config, changed_on_disk) = match result {
                Ok(files) => files,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            let new = disk.key().clone();
            let Some(old) = self.documents.retarget(id, disk) else {
                if self
                    .documents
                    .tabs
                    .iter()
                    .any(|doc| doc.id != id && doc.key() == Some(&new))
                {
                    errors.push(format!(
                        "{}: The destination is already open",
                        new.path().display()
                    ));
                }
                continue;
            };
            if changed_on_disk {
                self.rename_conflicts.insert(id);
                conflict.get_or_insert(id);
            }
            let language_changed = match (
                tempest_syntax::language_for_path(old.path()),
                tempest_syntax::language_for_path(new.path()),
            ) {
                (Some(old), Some(new)) => !std::ptr::eq(old, new),
                (None, None) => false,
                _ => true,
            };
            let doc = self.documents.get_mut(id).unwrap();
            doc.diagnostics = Default::default();
            doc.editorconfig = Some(config);
            if language_changed {
                doc.syntax = Default::default();
                self.request_syntax(id, Vec::new(), cx);
            }
            aliases.insert(old, new);
        }
        self.documents.recent.rekey(|key| aliases.get(key).cloned());
        self.history.rekey(|key| aliases.get(key).cloned());
        self.sync_language_server(cx);
        if self.dialog.is_none()
            && self.save_batch.is_none()
            && let Some(id) = conflict
        {
            self.show_save_conflict(id, false);
        }
        if !errors.is_empty() {
            self.file_operation_notice(
                "Renamed on disk but could not retarget open files",
                errors.join(
                    "
",
                ),
                cx,
            );
        }
    }

    fn prepare_file_operation(
        &mut self,
        path: &Path,
        canonical: &Path,
        cx: &mut Context<Self>,
    ) -> Result<Vec<DocumentId>, String> {
        self.commit_composition();
        let ids: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter(|doc| {
                !doc.is_diff() && (doc.path.starts_with(path) || doc.path.starts_with(canonical))
            })
            .map(|doc| doc.id)
            .collect();
        for &id in &ids {
            self.flush_document_syntax(id, cx);
            self.documents.prepare_document(id);
        }
        self.sync_navigation_history();
        for &id in &ids {
            let doc = self.documents.get(id).unwrap();
            if doc.merge().is_some() {
                return Err(crate::merge_view::MERGE_SAVE_NOTICE.into());
            }
            if doc.buffer.is_none() || doc.file.is_none() {
                return Err(format!(
                    "{} is still opening or has a file operation in progress",
                    doc.name()
                ));
            }
        }
        Ok(ids)
    }

    fn lock_files(&mut self, ids: &[DocumentId]) -> Vec<(DocumentId, FileState)> {
        ids.iter()
            .map(|&id| {
                (
                    id,
                    self.documents
                        .get_mut(id)
                        .unwrap()
                        .file
                        .take()
                        .expect("prepared document"),
                )
            })
            .collect()
    }

    fn restore_locked_files(&mut self, files: Vec<(DocumentId, FileState)>) {
        for (id, file) in files {
            if let Some(doc) = self.documents.get_mut(id) {
                doc.file = Some(file);
            }
        }
    }

    pub(crate) fn request_trash(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.file_operation || self.dialog.is_some() {
            return;
        }
        let identity = match TrashIdentity::at(&path) {
            Ok(identity) => identity,
            Err(error) => {
                self.file_operation_notice("Could not move item to Trash", error.to_string(), cx);
                return;
            }
        };
        self.file_operation = true;
        let root = self.canonical_file_operation_root.clone();
        let task = cx.background_executor().spawn(async move {
            let canonical = checked_project_item(root.as_deref(), &path)?;
            Ok::<_, io::Error>(PendingTrash {
                path,
                canonical,
                identity,
            })
        });
        cx.spawn(async move |this, cx| {
            let target = task.await;
            let _ = this.update(cx, |this, cx| {
                this.file_operation = false;
                match target {
                    Ok(target) if this.dialog.is_none() => this.prepare_trash(target, cx),
                    Ok(_) => (),
                    Err(error) => this.file_operation_notice(
                        "Could not move item to Trash",
                        error.to_string(),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn prepare_trash(&mut self, target: PendingTrash, cx: &mut Context<Self>) {
        let ids = match self.prepare_file_operation(&target.path, &target.canonical, cx) {
            Ok(ids) => ids,
            Err(error) => {
                self.file_operation_notice("Could not move item to Trash", error, cx);
                return;
            }
        };
        let dirty = ids
            .iter()
            .filter(|&&id| self.documents.get(id).is_some_and(|doc| doc.dirty))
            .count();
        if dirty == 0 {
            self.trash_item(target, ids, cx);
            return;
        }
        let title = if dirty == 1 {
            "1 file has unsaved changes".to_owned()
        } else {
            format!("{dirty} files have unsaved changes")
        };
        self.dialog = Some(Dialog {
            kind: Kind::TrashPrompt,
            busy: false,
            close_after_save: false,
            glyph: "icons/shield-exclamation-point.svg",
            title,
            path: Some(target.path.to_string_lossy().into_owned()),
            body: "Move to Trash and discard the unsaved changes?".into(),
            buttons: vec![
                Button {
                    choice: Choice::Cancel,
                    title: "Cancel",
                    primary: true,
                },
                Button {
                    choice: Choice::DontSave,
                    title: TRASH_BUTTON,
                    primary: false,
                },
            ],
            focused: 0,
            document: None,
        });
        self.pending_trash = Some(target);
        cx.notify();
    }

    pub(crate) fn trash_prompt_matches(&self) -> bool {
        self.pending_trash.is_some()
            && self
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.kind == Kind::TrashPrompt)
    }

    pub(crate) fn clear_replaced_trash_prompt(&mut self) {
        if self.pending_trash.is_some() && !self.trash_prompt_matches() {
            self.pending_trash = None;
        }
    }

    pub(crate) fn respond_workbench_dialog(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.clear_replaced_trash_prompt();
        if let Some(pending) = self.pending_trash.take() {
            self.dialog = None;
            if choice == Choice::DontSave {
                match self.prepare_file_operation(&pending.path, &pending.canonical, cx) {
                    Ok(ids) => self.trash_item(pending, ids, cx),
                    Err(error) => {
                        self.file_operation_notice("Could not move item to Trash", error, cx)
                    }
                }
            }
            cx.notify();
        } else {
            self.respond_dialog(choice, cx);
        }
    }

    pub(crate) fn active_document_is_trashing(&self) -> bool {
        self.documents
            .active
            .is_some_and(|id| self.trash_documents.contains(&id))
    }

    fn trash_item(&mut self, target: PendingTrash, ids: Vec<DocumentId>, cx: &mut Context<Self>) {
        self.file_operation = true;
        let locked = self.lock_files(&ids);
        let versions: Vec<_> = ids
            .iter()
            .map(|&id| (id, self.documents.get(id).unwrap().history.version()))
            .collect();
        self.trash_documents = ids;
        let mut busy = Dialog::notice("Moving item to Trash…".into(), String::new());
        busy.kind = Kind::TrashBusy;
        busy.busy = true;
        self.dialog = Some(busy);
        #[cfg(test)]
        let test_trash = self.test_trash_directory.clone();
        #[cfg(test)]
        let gate = self.test_trash_gate.take();
        let root = self.canonical_file_operation_root.clone();
        let task = cx.background_executor().spawn(async move {
            #[cfg(test)]
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            let result = (|| {
                let item = checked_project_item(root.as_deref(), &target.path)?;
                if item != target.canonical || TrashIdentity::at(&item)? != target.identity {
                    return Err(io::Error::other(
                        "The selected item changed before it could be moved to Trash",
                    ));
                }
                #[cfg(test)]
                if let Some(directory) = test_trash {
                    return file_ops::exclusive_rename(
                        &item,
                        &directory.join(item.file_name().unwrap()),
                    );
                }
                crate::trash::move_to_trash(&item).map(drop)
            })();
            (target, result)
        });
        cx.spawn(async move |this, cx| {
            let (
                PendingTrash {
                    path, canonical, ..
                },
                result,
            ) = task.await;
            let _ =
                this.update(cx, |this, cx| {
                    this.file_operation = false;
                    this.trash_documents.clear();
                    if this
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.kind == Kind::TrashBusy)
                    {
                        this.dialog = None;
                    }
                    this.restore_locked_files(locked);
                    match result {
                        Ok(()) => {
                            this.navigation.invalidate();
                            let mut kept_dirty = false;
                            for (id, version) in versions {
                                if this.documents.get(id).is_some_and(|doc| {
                                    doc.dirty && doc.history.version() != version
                                }) {
                                    kept_dirty = true;
                                } else {
                                    this.documents.close(id);
                                }
                            }
                            this.documents.breakpoints.forget(&canonical);
                            for doc in &mut this.documents.tabs {
                                if doc
                                    .key()
                                    .is_some_and(|key| key.path().starts_with(&canonical))
                                {
                                    doc.breakpoints = Default::default();
                                }
                            }
                            this.sync_navigation_history();
                            this.history.forget(&canonical);
                            this.documents.recent.forget(&canonical);
                            this.ensure_active_tab_visible();
                            this.sync_language_server(cx);
                            this.refresh_file_parent(&path, None, cx);
                            if kept_dirty {
                                this.file_operation_notice(
                                    "Item moved to Trash",
                                    "Tabs with newer unsaved changes were kept open.".into(),
                                    cx,
                                );
                            }
                        }
                        Err(error) => this.file_operation_notice(
                            "Could not move item to Trash",
                            error.to_string(),
                            cx,
                        ),
                    }
                    cx.notify();
                });
        })
        .detach();
        cx.notify();
    }

    fn refresh_file_parent(
        &mut self,
        path: &Path,
        select: Option<(PathBuf, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.quick_open_index = None;
        if let (Some(parent), Some(tree)) = (path.parent(), &self.project) {
            tree.update(cx, |tree: &mut ProjectTree, cx| {
                tree.refresh_after_file_operation(parent.to_owned(), select, cx);
            });
        }
        cx.notify();
    }

    fn file_operation_notice(&mut self, title: &str, error: String, cx: &mut Context<Self>) {
        self.replace_dialog(Some(Dialog::notice(title.into(), error)));
        cx.notify();
    }
}

#[cfg(test)]
#[path = "file_ops_tests.rs"]
mod file_ops_tests;
