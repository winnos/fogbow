//! The Move to File picker stages the server's edit in Refactor Preview.
use crate::{
    foundation::Foundation,
    refactor::Origin,
    state::{
        intention_bulb::Target,
        line_input::LineInput,
        lsp::{Answer, Query, REFACTOR_PREVIEW_WAITING},
        move_symbol::{self as model, Excludes, Moved},
        popup::{Effect, Files},
        refactor::EditPlan,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};
use gpui::{prelude::*, *};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tempest_lsp::code_action::{Action, Purpose, with_move_target};
use tempest_text::{Buffer, SelectionSet};
use unicode_segmentation::UnicodeSegmentation;

const STALE: &str = "The file changed. Run Move Symbol again.";
const BUSY: &str = "Try again after the current operation completes.";
const COMPUTING: &str = "Computing move…";

pub(crate) fn needs_target(action: &Action) -> bool {
    action.kind.as_deref() == Some("refactor.move.file")
}

struct Destinations {
    files: Files,
    moved: Moved,
    excluded: Excludes,
}

pub(crate) struct Session {
    generation: u64,
    root: PathBuf,
    project: PathBuf,
    target: Target,
    action: Action,
    preparing: bool,
    index_failed: bool,
    destinations: Option<Arc<Destinations>>,
    filter_revision: Arc<AtomicU64>,
    requested_query: Option<String>,
    request: Option<Task<()>>,
    requested_path_revision: Option<u64>,
    pub(crate) path_mode: bool,
    pub(crate) message: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.filter_revision.fetch_add(1, Ordering::Relaxed);
    }
}

enum Destination {
    Existing(PathBuf, HashMap<PathBuf, Buffer>),
    New(String),
}

impl Destination {
    fn check(self, root: &Path, source: &Path, choices: &Destinations) -> Result<PathBuf, String> {
        let Moved { has_jsx, .. } = choices.moved;
        match self {
            Self::New(value) => {
                model::validate_new_path(root, source, &value, has_jsx, &choices.excluded)
                    .map_err(|error| error.to_string())
            }
            Self::Existing(relative, open_buffers) => {
                let candidate = root.join(&relative);
                let path = candidate.canonicalize().map_err(|_| STALE.to_owned())?;
                if path == source {
                    return Err(model::SAME_FILE.into());
                }
                model::check_destination(root, source, &path, has_jsx, &choices.excluded)
                    .map_err(|error| error.to_string())?;
                if path != candidate || !path.is_file() {
                    return Err(STALE.into());
                }
                let buffer = match open_buffers.get(&path) {
                    Some(buffer) => buffer.snapshot(),
                    None => {
                        Buffer::new(&std::fs::read_to_string(&path).map_err(|_| STALE.to_owned())?)
                    }
                };
                let tree = model::parse(&path, &buffer).ok_or_else(|| STALE.to_owned())?;
                let target = tempest_syntax::top_level::scan(&tree, &buffer);
                if let Some(message) =
                    model::conflict(&choices.moved, &target, source, &path, &relative).or_else(
                        || {
                            model::wildcard_conflict(
                                &choices.moved,
                                &target,
                                source,
                                &path,
                                &relative,
                                &open_buffers,
                            )
                        },
                    )
                {
                    return Err(message);
                }
                Ok(path)
            }
        }
    }
}

impl Foundation {
    pub(crate) fn move_symbol_eligible(&self, target: &Target) -> bool {
        self.documents
            .get(target.document)
            .filter(|doc| doc.version == target.version)
            .and_then(|doc| {
                Moved::scan(
                    target.key.path(),
                    &doc.syntax_snapshot()?,
                    doc.syntax.tree(doc.version).cloned(),
                    target.selection.range(),
                )
            })
            .is_some()
    }

    pub(crate) fn move_symbol(&self) -> Option<&Session> {
        self.popup.as_ref()?;
        self.move_symbol
            .as_ref()
            .filter(|session| session.generation == self.popup_generation)
    }

    pub(crate) fn open_move_symbol(
        &mut self,
        target: Target,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((root, project)) = self
            .canonical_file_operation_root
            .clone()
            .zip(self.project_root.clone())
        else {
            self.refactor_unavailable(crate::state::refactor_menu::Family::Move, cx);
            return;
        };
        if !target.key.path().starts_with(&root) || !model::is_script(target.key.path()) {
            self.refactor_unavailable(crate::state::refactor_menu::Family::Move, cx);
            return;
        }
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.begin_popup(true, window, cx);
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup = Some(crate::popup::Session::empty(max));
        let index = self.move_symbol_index(&project);
        if index.is_none() && project == root {
            self.ensure_quick_open_index(project.clone(), None, cx);
        }
        self.move_symbol = Some(Session {
            generation: self.popup_generation,
            root,
            project,
            target,
            action,
            preparing: false,
            index_failed: false,
            destinations: None,
            filter_revision: Arc::default(),
            requested_query: None,
            request: None,
            requested_path_revision: None,
            path_mode: false,
            message: None,
        });
        self.sync_move_symbol(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn move_symbol_index(&self, project: &Path) -> Option<Arc<Files>> {
        self.quick_open_index
            .as_ref()
            .filter(|index| index.root == project)
            .cloned()
    }

    pub(crate) fn move_symbol_index_failed(&mut self, project: &Path) {
        if let Some(session) = self
            .move_symbol
            .as_mut()
            .filter(|session| session.project == project)
        {
            session.index_failed = true;
        }
    }

    pub(crate) fn sync_move_symbol(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.move_symbol() else {
            return;
        };
        if session.path_mode {
            self.cancel_edited_move_path(cx);
            return;
        }
        if session.destinations.is_none() {
            self.prepare_move_destinations(cx);
            return;
        }
        let query = self.line_input.as_ref().unwrap().buffer.serialize();
        let session = self.move_symbol.as_mut().unwrap();
        if session.requested_query.as_ref() == Some(&query) {
            return;
        }
        if session.request.is_none() && session.requested_query.is_some() {
            session.message = None;
        }
        session.requested_query = Some(query.clone());
        let revision = session.filter_revision.fetch_add(1, Ordering::Relaxed) + 1;
        let filter_revision = session.filter_revision.clone();
        let generation = session.generation;
        let destinations = session.destinations.clone().unwrap();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    destinations.files.matching_cancellable(&query, || {
                        filter_revision.load(Ordering::Relaxed) != revision
                    })
                })
                .await;
            if let Some(result) = result {
                let _ = this.update(cx, |this, cx| {
                    if this.move_symbol().is_some_and(|session| {
                        session.generation == generation
                            && !session.path_mode
                            && session.filter_revision.load(Ordering::Relaxed) == revision
                    }) {
                        let popup = this.popup.as_mut().unwrap();
                        popup.state = result;
                        popup.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn prepare_move_destinations(&mut self, cx: &mut Context<Self>) {
        let session = self.move_symbol().unwrap();
        if session.preparing {
            return;
        }
        let index = self.move_symbol_index(&session.project);
        let aliased = session.project != session.root;
        if index.is_none() && !aliased && !session.index_failed {
            return;
        }
        let target = session.target.clone();
        let generation = session.generation;
        let root = session.root.clone();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.move_symbol.as_mut().unwrap().preparing = true;
        let Some(doc) = self
            .documents
            .get(target.document)
            .filter(|doc| doc.version == target.version)
        else {
            self.move_symbol_message(STALE.into(), cx);
            return;
        };
        let Some(buffer) = doc.syntax_snapshot() else {
            self.move_symbol_message(STALE.into(), cx);
            return;
        };
        let tree = doc.syntax.tree(doc.version).cloned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let source = target.key.path();
                    let relative = source.strip_prefix(&root).ok()?;
                    let moved = Moved::scan(source, &buffer, tree, target.selection.range())?;
                    let excluded = Excludes::read(&root, source);
                    let canonical_index = if index.is_none() && aliased {
                        // The index walker rejects a symlink root, so walk its canonical spelling.
                        tempest_project::index_files(&root).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let indexed = index
                        .as_ref()
                        .map_or(canonical_index.as_slice(), |index| &index.paths);
                    let mut paths = model::targets(indexed, relative, moved.has_jsx, &excluded);
                    paths.insert(0, model::NEW_FILE.into());
                    Some(Destinations {
                        files: Files::new(root, paths, max),
                        moved,
                        excluded,
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .move_symbol()
                    .is_none_or(|session| session.generation != generation)
                {
                    return;
                }
                if let Some(destinations) = result {
                    this.move_symbol.as_mut().unwrap().destinations = Some(Arc::new(destinations));
                    this.sync_move_symbol(cx);
                    cx.notify();
                } else {
                    this.move_symbol_message(STALE.into(), cx);
                }
            });
        })
        .detach();
    }

    fn move_symbol_message(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.move_symbol {
            session.message = Some(message);
        }
        cx.notify();
    }

    fn move_symbol_busy(&self) -> Option<&'static str> {
        if self.refactor.pending_action.is_some() || self.refactor.preview.is_some() {
            return Some(REFACTOR_PREVIEW_WAITING);
        }
        (self.refactor.applying || self.file_operation || self.save_batch.is_some()).then_some(BUSY)
    }

    pub(crate) fn accept_move_symbol_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.move_symbol() else {
            return;
        };
        let Some(choices) = &session.destinations else {
            return;
        };
        let input = self.line_input.as_ref().unwrap();
        if session.request.is_some()
            || session.path_mode
            || input.composition().is_some()
            || self.popup.as_ref().unwrap().state.query() != input.buffer.serialize()
        {
            return;
        }
        if index == 0 {
            let source = session
                .target
                .key
                .path()
                .strip_prefix(&session.root)
                .unwrap();
            let path = model::default_new_path(
                source,
                choices.moved.names.first().map(String::as_str),
                choices.moved.has_jsx,
            );
            self.move_symbol.as_mut().unwrap().path_mode = true;
            self.replace_move_symbol_input(&path, window, cx);
        } else if let Some(relative) = choices.files.paths.get(index) {
            let open_buffers = self
                .documents
                .tabs
                .iter()
                .filter_map(|doc| {
                    Some((
                        doc.key()?.path().to_owned(),
                        doc.buffer.as_ref()?.snapshot(),
                    ))
                })
                .collect();
            self.request_move_symbol(
                Destination::Existing(relative.clone(), open_buffers),
                window,
                cx,
            );
        }
    }

    fn replace_move_symbol_input(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.line_input = Some(LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..Default::default()
        });
        let session = self.move_symbol.as_mut().unwrap();
        session.filter_revision.fetch_add(1, Ordering::Relaxed);
        session.requested_query = None;
        session.request = None;
        session.requested_path_revision = None;
        session.message = None;
        self.input.composition_generation += 1;
        self.input.line_bounds = None;
        self.popup.as_ref().unwrap().query_scroll.set(0.);
        self.reset_caret(cx);
        self.sync_move_symbol(cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    fn request_move_symbol(
        &mut self,
        destination: Destination,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_edited_move_path(cx);
        let session = self.move_symbol().unwrap();
        if session.request.is_some() {
            return;
        }
        if let Some(message) = self.move_symbol_busy() {
            self.move_symbol_message(message.into(), cx);
            return;
        }
        let Some(choices) = session.destinations.clone() else {
            return;
        };
        if self.intentions_target().as_ref() != Some(&session.target) {
            self.move_symbol_message(STALE.into(), cx);
            return;
        }
        let target = session.target.clone();
        let root = session.root.clone();
        let generation = session.generation;
        let path_revision = session
            .path_mode
            .then(|| self.line_input.as_ref().unwrap().revision);
        let versions = self.refactor_sources().versions();
        let window = window.window_handle();
        self.move_symbol.as_mut().unwrap().message = None;
        let task = cx.spawn(async move |this, cx| {
            let source = target.key.clone();
            let checked = cx
                .background_executor()
                .spawn(async move { destination.check(&root, source.path(), &choices) })
                .await;
            let Ok(request) = this.update(cx, |this, _| -> Result<_, String> {
                this.check_move_request(generation, &target, path_revision)?;
                let path = checked?;
                let action = with_move_target(&this.move_symbol().unwrap().action, &path)
                    .ok_or_else(|| "TypeScript could not move to that path".to_owned())?;
                this.intentions_request(
                    &target,
                    Query::Deliver {
                        action,
                        purpose: Purpose::Preview,
                    },
                )
                .ok_or_else(|| STALE.to_owned())
            }) else {
                return;
            };
            let answer = match request {
                Ok(incoming) => match incoming.await {
                    Ok(Ok(Answer::Delivered(delivered))) => Ok(model::prepare_delivery(delivered)),
                    Ok(Err(error)) => Err(model::failure(&error)),
                    _ => Err(model::NO_CHANGES.into()),
                },
                Err(error) => Err(error),
            };
            let result = match answer {
                Ok(delivered) => {
                    let Ok(plan) = this.update(cx, |this, cx| {
                        this.check_move_request(generation, &target, path_revision)?;
                        this.resolve_intention(delivered, &target, "Move to File", &versions, cx)
                            .ok_or_else(|| model::NO_CHANGES.to_owned())
                    }) else {
                        return;
                    };
                    match plan {
                        Ok(plan) => plan.await.map(|prepared| prepared.plan),
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            };
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.finish_move_symbol(generation, &target, path_revision, result, window, cx)
                });
            });
        });
        let session = self.move_symbol.as_mut().unwrap();
        session.request = Some(task);
        session.requested_path_revision = path_revision;
        cx.notify();
    }

    fn move_path_is_current(&self, revision: Option<u64>) -> bool {
        self.move_symbol().is_some_and(|session| match revision {
            Some(revision) => {
                session.path_mode
                    && self.line_input.as_ref().is_some_and(|input| {
                        input.revision == revision && input.composition().is_none()
                    })
            }
            None => !session.path_mode,
        })
    }

    fn cancel_edited_move_path(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self
            .move_symbol()
            .and_then(|session| session.requested_path_revision)
        else {
            return;
        };
        if !self.move_path_is_current(Some(revision)) {
            let session = self.move_symbol.as_mut().unwrap();
            session.request = None;
            session.requested_path_revision = None;
            cx.notify();
        }
    }

    fn check_move_request(
        &self,
        generation: u64,
        target: &Target,
        path_revision: Option<u64>,
    ) -> Result<(), String> {
        if self.move_symbol().is_none_or(|session| {
            session.generation != generation
                || self.canonical_file_operation_root.as_ref() != Some(&session.root)
        }) || self.intentions_target().as_ref() != Some(target)
            || !self.move_path_is_current(path_revision)
        {
            return Err(STALE.into());
        }
        self.move_symbol_busy()
            .map_or(Ok(()), |message| Err(message.into()))
    }

    fn finish_move_symbol(
        &mut self,
        generation: u64,
        target: &Target,
        path_revision: Option<u64>,
        result: Result<EditPlan, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_edited_move_path(cx);
        let Some(session) = self.move_symbol.as_mut().filter(|session| {
            session.generation == generation && session.requested_path_revision == path_revision
        }) else {
            return;
        };
        session.request = None;
        session.requested_path_revision = None;
        match self
            .check_move_request(generation, target, path_revision)
            .and(result)
        {
            Ok(plan) => {
                self.close_popup(window, cx);
                let mut origin = Origin::new(&plan.label);
                origin.preview = true;
                self.start_refactor(plan, origin, cx);
            }
            Err(message) => self.move_symbol_message(message, cx),
        }
    }

    pub(crate) fn move_symbol_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let input = self.line_input.as_ref().unwrap();
        if input.composition().is_some() {
            match key {
                "enter" => self.commit_composition(),
                "escape" => self.clear_composition(),
                "tab" | "up" | "down" | "pageup" | "pagedown" => return true,
                "backspace" if !event.keystroke.modifiers.modified() => {
                    self.backspace_move_symbol_mark(window, cx);
                    return true;
                }
                _ => return false,
            }
            self.reset_caret(cx);
            self.sync_move_symbol(cx);
            window.notify_text_input_changed(&self.focus_handle);
            return true;
        }
        if self.move_symbol().unwrap().path_mode {
            return match key {
                "escape" => {
                    self.move_symbol.as_mut().unwrap().path_mode = false;
                    self.replace_move_symbol_input("", window, cx);
                    true
                }
                "enter" => {
                    self.request_move_symbol(
                        Destination::New(input.buffer.serialize()),
                        window,
                        cx,
                    );
                    true
                }
                "tab" => true,
                _ => false,
            };
        }
        if key == "escape" {
            self.close_popup(window, cx);
            return true;
        }
        if !matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter" | "tab") {
            return false;
        }
        self.sync_move_symbol(cx);
        let popup = self.popup.as_mut().unwrap();
        match popup.state.key(key) {
            Effect::Accept(index) => self.accept_move_symbol_row(index, window, cx),
            Effect::Move => {
                if let Some(row) = popup.state.selected {
                    popup.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                }
                cx.notify();
            }
            _ => {}
        }
        true
    }

    fn backspace_move_symbol_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mark = self.line_input.as_ref().unwrap().composition().unwrap();
        let mut range = mark.selected.clone();
        if range.is_empty() {
            let Some((start, _)) = mark.text[..range.end].grapheme_indices(true).next_back() else {
                return;
            };
            range.start = start;
        }
        let caret = mark.text[..range.start].encode_utf16().count();
        let mut text = mark.text.clone();
        text.replace_range(range, "");
        if text.is_empty() {
            self.clear_composition();
            self.reset_caret(cx);
            window.notify_text_input_changed(&self.focus_handle);
        } else {
            self.replace_and_mark_text_in_range(None, &text, Some(caret..caret), window, cx);
        }
    }

    pub(crate) fn render_move_symbol(
        &self,
        popup: &crate::popup::Session,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.move_symbol()?;
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let width = length(s.metric.picker_width.min(size.width.into()));
        let ring = a.theme.shadow.popover.ring.width;
        let count = popup.state.filtered.len();
        let rows = count.min(s.metric.picker_max_rows as usize);
        let message = if session.request.is_some() {
            Some(COMPUTING)
        } else {
            session.message.as_deref()
        };
        let status = |text: SharedString| {
            div()
                .min_h(length(s.metric.picker_row_height))
                .flex()
                .items_center()
                .px(length(s.metric.menu_row_padding_x))
                .child(text)
        };
        let panel = div()
            .id("move-symbol")
            .debug_selector(|| "move-symbol".into())
            .absolute()
            .left((size.width - width) / 2.)
            .top(length(
                (f32::from(size.height) * s.metric.picker_top_fraction).round(),
            ))
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring))
            .border_color(color(a.theme.shadow.popover.ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(status(model::TITLE.into()).text_color(color(c.text_primary)))
            .child(
                div()
                    .id("move-symbol-input")
                    .debug_selector(|| "move-symbol-input".into())
                    .relative()
                    .h(length(s.metric.picker_input_height))
                    .border_t(length(s.border.hairline))
                    .border_b(length(s.border.hairline))
                    .border_color(color(c.border_default))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            if let Some(popup) = &mut this.popup {
                                popup.query_dragging = true;
                            }
                        }),
                    )
                    .child(self.line_input_element(cx)),
            )
            .when(!session.path_mode, |panel| {
                panel.child(
                    div()
                        .p(length(s.metric.menu_inset - ring))
                        .when(rows > 0, |list| {
                            list.child(
                                uniform_list(
                                    "move-symbol-list",
                                    count,
                                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                        let a = cx.global::<ThemeAdapter>();
                                        range.map(|row| this.popup_row(row, a, cx)).collect()
                                    }),
                                )
                                .h(length(rows as f32 * s.metric.picker_row_height))
                                .track_scroll(&popup.scroll),
                            )
                        })
                        .when(rows == 0, |list| {
                            let empty = if session.destinations.is_none() && message.is_none() {
                                "Indexing files…"
                            } else {
                                "No matching destination files"
                            };
                            list.child(
                                status(empty.into())
                                    .debug_selector(|| "move-symbol-empty".into())
                                    .text_color(color(c.text_muted)),
                            )
                        }),
                )
            })
            .children(message.map(|message| {
                status(message.to_owned().into())
                    .debug_selector(|| "move-symbol-message".into())
                    .text_color(color(if session.request.is_some() {
                        c.text_muted
                    } else {
                        c.diag_error
                    }))
            }));
        Some(panel.into_any_element())
    }
}

impl Foundation {
    pub(crate) fn arrange_move_symbol_scene_error(
        &mut self,
        relative: &Path,
        new_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.move_symbol().unwrap();
        let Some(choices) = &session.destinations else {
            return;
        };
        if session.message.is_some() {
            return;
        }
        let destination = if new_file {
            Destination::New(relative.display().to_string())
        } else {
            Destination::Existing(relative.to_owned(), HashMap::new())
        };
        let Err(message) = destination.check(&session.root, session.target.key.path(), choices)
        else {
            return;
        };
        if new_file {
            self.accept_move_symbol_row(0, window, cx);
            if !self.move_symbol().unwrap().path_mode {
                return;
            }
            self.replace_move_symbol_input(&relative.display().to_string(), window, cx);
        }
        self.input.line_bounds = None;
        self.move_symbol_message(message, cx);
        self.hold_scene_caret(cx);
    }
}
