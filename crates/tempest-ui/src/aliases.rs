use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::future::{Either, select};
use gpui::{Context, Entity, EntityInputHandler};
use tempest_lsp::lifecycle::Encoding;
use tempest_project::{DocumentKey, TrustStore};
use tempest_resolve::{AliasTable, Via, enumerate};
use tempest_syntax::{SyntaxState, module_refs};

use crate::{
    foundation::Foundation,
    state::{
        aliases::AliasCache,
        completion::List,
        documents::Document,
        lsp::{
            Additional, Command, DefinitionTarget, ItemAnswer, ItemPayload, ItemRanges, MainEdit,
        },
    },
    tree::{ProjectFilesChanged, ProjectTree, TailwindInputsRescan},
    web_definition::LOCAL_DEFINITION_GENERATION,
};

pub(crate) const COMPLETION_GENERATION: u64 = u64::MAX - 1;

#[derive(Clone)]
pub(crate) struct AliasProject {
    pub root: PathBuf,
    pub trust_directory: PathBuf,
    pub cache: AliasCache,
}

impl AliasProject {
    pub fn table(&self, directory: &Path) -> Option<Arc<AliasTable>> {
        let trust = TrustStore::load(&self.trust_directory);
        self.cache.table(&self.root, directory, &trust).ok()
    }
}

pub(crate) struct ImportCompletion {
    project: AliasProject,
    directory: PathBuf,
    range: Range<usize>,
    prefix: String,
}

impl ImportCompletion {
    pub(crate) fn rows(self) -> (Range<usize>, Vec<String>) {
        let rows = self
            .project
            .table(&self.directory)
            .map_or_else(Vec::new, |table| {
                enumerate(&table, &self.directory, &self.prefix)
            });
        (self.range, rows)
    }
}

pub(crate) fn completion_rows(
    labels: Vec<String>,
    range: Range<usize>,
    version: u64,
    original: Option<&List>,
) -> Vec<ItemAnswer> {
    let existing: HashSet<_> = original
        .into_iter()
        .flat_map(|list| list.payload.iter().map(|item| item.label.as_str()))
        .collect();
    labels
        .into_iter()
        .filter(|label| !existing.contains(label.as_str()))
        .map(|label| ItemAnswer {
            payload: ItemPayload {
                kind: if label.ends_with('/') { 19 } else { 17 },
                label: label.clone(),
                label_detail: None,
                label_description: None,
                detail: None,
                documentation: None,
                deprecated: false,
                preselect: false,
                sort_text: None,
                filter_text: label.clone(),
                insert: label,
                snippet: false,
                edit_text: None,
                raw: Arc::new(serde_json::Value::Null),
            },
            ranges: ItemRanges {
                version,
                main: MainEdit::Range(range.clone()),
                additional: Additional::Valid(Vec::new()),
            },
        })
        .collect()
}

fn specifier(doc: &Document) -> Option<Range<usize>> {
    crate::refactor_gen::script_language(&doc.path)?;
    let buffer = doc.buffer.as_ref()?;
    let tree = doc.syntax.tree(doc.version)?;
    module_refs::specifier_at(tree, buffer, doc.selections.selections[0].head)
}

fn bare(text: &str) -> bool {
    !text.starts_with(['.', '/']) && !text.contains('\\')
}

fn can_complete(doc: &Document) -> Option<(Range<usize>, String)> {
    if !doc.mode.language_features_enabled()
        || doc.syntax.pending_command.is_some()
        || doc.completion.pending.is_some()
        || doc.read_only_reason.is_some()
    {
        return None;
    }
    let range = specifier(doc)?;
    let prefix = doc
        .buffer
        .as_ref()?
        .slice(range.start..doc.selections.selections[0].head)
        .ok()?
        .to_string();
    bare(&prefix).then_some((range, prefix))
}

impl Foundation {
    pub(crate) fn alias_project(&self) -> Option<AliasProject> {
        let trust = self
            .folder_trust
            .as_ref()
            .filter(|trust| trust.answer() == Some(true))?;
        Some(AliasProject {
            root: self.canonical_file_operation_root.clone()?,
            trust_directory: trust.store().directory().to_owned(),
            cache: self.alias_cache.clone(),
        })
    }

    pub(crate) fn attach_alias_watcher(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        self.alias_cache.clear();
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, _| {
            if this.project.as_ref() == Some(&project)
                && let Some(root) = &this.canonical_file_operation_root
            {
                this.alias_cache.changed(root, &event.0);
            }
        })
        .detach();
        cx.subscribe(project, |this, project, _: &TailwindInputsRescan, _| {
            if this.project.as_ref() == Some(&project) {
                this.alias_cache.clear();
            }
        })
        .detach();
    }

    pub(crate) fn alias_completion_available(&self) -> bool {
        self.alias_project().is_some()
            && self.composition().is_none()
            && self.documents.active().and_then(can_complete).is_some()
    }

    pub(crate) fn capture_alias_completion(
        &self,
        doc: &Document,
        manual: bool,
    ) -> Option<ImportCompletion> {
        if !manual && self.power_save() {
            return None;
        }
        let (range, prefix) = can_complete(doc)?;
        Some(ImportCompletion {
            project: self.alias_project()?,
            directory: doc.key()?.path().parent()?.to_owned(),
            range,
            prefix,
        })
    }

    pub(crate) fn alias_definition_available(&self) -> bool {
        self.alias_project().is_some()
            && self.documents.active().is_some_and(|doc| {
                specifier(doc)
                    .and_then(|range| Some(doc.buffer.as_ref()?.slice(range).ok()?.to_string()))
                    .is_some_and(|path| !path.is_empty() && bare(&path))
            })
    }

    pub(crate) fn start_alias_definition(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(project) = self.alias_project() else {
            return false;
        };
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.mode.language_features_enabled())
        else {
            return false;
        };
        let Some((key, buffer, tree)) = doc
            .key()
            .zip(doc.buffer.as_ref())
            .zip(doc.syntax.tree(doc.version))
            .map(|((key, buffer), tree)| (key.clone(), buffer, tree))
        else {
            return false;
        };
        let caret = doc.selections.selections[0].head;
        let (specifier, export) = if let Some(range) = specifier(doc) {
            let Ok(text) = buffer.slice(range) else {
                return false;
            };
            (text.to_string(), None)
        } else {
            if crate::refactor_gen::script_language(&doc.path).is_none() {
                return false;
            }
            let Some((export, specifier)) = module_refs::named_import_at(tree, buffer, caret)
            else {
                return false;
            };
            (specifier, Some(export))
        };
        if specifier.is_empty() || !bare(&specifier) {
            return false;
        }
        let id = doc.id;
        let version = doc.version;
        self.sync_language_server(cx);
        // A named import takes the same TypeScript definition route as other source identifiers.
        let incoming = export.as_ref().and_then(|_| {
            let connection = self.lsp_status.connection.as_ref()?;
            let session = self.lsp_session.as_ref()?;
            if self.lsp_attached.get(&id) != Some(&key) {
                return None;
            }
            let (reply, incoming) = tokio::sync::oneshot::channel();
            session.send(Command::Definition {
                key: key.clone(),
                byte: caret,
                version,
                generation: connection.generation,
                reply,
            });
            Some((incoming, connection.generation))
        });
        let generation = incoming
            .as_ref()
            .map_or(LOCAL_DEFINITION_GENERATION, |(_, generation)| *generation);
        let request = self.navigation.checkpoint(&self.documents, generation);
        self.definition_pending += 1;
        self.tooltips.hide_on_input();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let fallback = export.is_none();
            let definition = async move {
                if let Some((incoming, _)) = incoming {
                    match incoming.await {
                        Ok(Ok(Some(target))) => return Some(target),
                        Ok(Ok(None)) => {}
                        _ => return None,
                    }
                }
                executor
                    .spawn(async move {
                        alias_target(&project, key.path(), &specifier, export.as_deref())
                    })
                    .await
            };
            let result = match select(Box::pin(definition), Box::pin(request.cancelled())).await {
                Either::Left((target, _)) => Some(target),
                Either::Right(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                cx.notify();
                if !this.definition_current(&request) || this.project_switch_waiting {
                    return;
                }
                if let Some(target) = result {
                    if let Some(target) = target {
                        this.navigate_symbol_target(request, target, cx);
                    } else if fallback {
                        this.continue_framework_definition(cx);
                    }
                }
            });
        })
        .detach();
        true
    }
}

fn alias_target(
    project: &AliasProject,
    importer: &Path,
    specifier: &str,
    export: Option<&str>,
) -> Option<DefinitionTarget> {
    let resolution = project.table(importer.parent()?)?.resolve(specifier)?;
    if !resolution.path.starts_with(&project.root)
        || !matches!(
            resolution.via,
            Via::BundlerAlias { .. } | Via::TsconfigPaths { .. }
        )
    {
        return None;
    }
    let encoding = Encoding::Utf8;
    let position = if let Some(export) = export {
        let language = crate::refactor_gen::script_language(&resolution.path)?;
        let (opened, _) = crate::document_view::read_document(
            resolution.path.clone(),
            Some(project.root.clone()),
        )
        .ok()?;
        let tree = SyntaxState::new(language, &opened.buffer).ok()?.snapshot();
        encoding.position(
            &opened.buffer,
            module_refs::named_export_at(&tree, &opened.buffer, export)?,
        )
    } else {
        tempest_lsp::sync::Position {
            line: 0,
            character: 0,
        }
    };
    Some(DefinitionTarget {
        key: DocumentKey::new(resolution.path).ok()?,
        position,
        encoding,
    })
}

impl Foundation {
    pub(crate) fn load_alias_settings(&mut self) {
        let setting = self.alias_project().map(|project| {
            let trust = TrustStore::load(&project.trust_directory);
            let selection = tempest_resolve::manual_selection(&project.root, &trust);
            let validation = tempest_resolve::manual_config(&project.root, &trust);
            (
                selection.ok().and_then(|config| config.relative),
                validation
                    .err()
                    .map(|error| relative_error(&project.root, &error)),
            )
        });
        let dialog = self.settings_dialog.as_mut().unwrap();
        dialog.alias_error = None;
        dialog.alias_manual = false;
        dialog.alias_path = Default::default();
        dialog.alias_status = None;
        match setting {
            Some((Some(path), error)) => {
                let path = if path.is_absolute() {
                    path.file_name().map(Path::new).unwrap_or(Path::new(""))
                } else {
                    &path
                }
                .to_string_lossy();
                dialog.alias_manual = true;
                dialog.alias_path.buffer = tempest_text::Buffer::new(&path);
                dialog.alias_path.selections = tempest_text::SelectionSet::caret(path.len());
                dialog.alias_error = error;
                if dialog.alias_error.is_none() {
                    dialog.alias_status = Some(format!("Using {path}"));
                }
            }
            Some((None, None)) => {
                dialog.alias_status = Some("Search for Vite and webpack config files".into())
            }
            Some((None, error)) => dialog.alias_error = error,
            None => {}
        }
    }

    pub(crate) fn apply_alias_settings(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.alias_project() else {
            return;
        };
        let dialog = self.settings_dialog.as_mut().unwrap();
        let path = dialog
            .alias_manual
            .then(|| dialog.alias_path.buffer.serialize());
        let trust = TrustStore::load(&project.trust_directory);
        match tempest_resolve::write_manual_config(
            &project.root,
            &trust,
            path.as_deref().map(Path::new),
        ) {
            Ok(()) => {
                self.alias_cache.clear();
                self.load_alias_settings();
            }
            Err(error) => dialog.alias_error = Some(relative_error(&project.root, &error)),
        }
        self.reset_caret(cx);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn import_alias_settings(
        &self,
        a: &crate::theme_adapter::ThemeAdapter,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        use crate::{
            popup::{QueryPaint, paint_query},
            settings_dialog::{page_heading, settings_button},
            state::measurement::Target,
            theme_adapter::{color, length},
        };
        use gpui::{ElementInputHandler, MouseButton, MouseDownEvent, canvas, div, prelude::*};

        let state = self.settings_dialog.as_ref().unwrap();
        let trusted = self.server_trust() == Some(true);
        let manual = state.alias_manual;
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        div()
            .flex()
            .flex_col()
            .gap(length(s.space.step_1))
            .child(page_heading("Import aliases", a))
            .when(!trusted, |el| {
                el.child("Trust this folder to resolve import aliases")
            })
            .when(trusted, |el| {
                el.child(
                    div().flex().gap(length(s.space.step_1)).children(
                        [
                            (false, "Automatic", "alias-automatic"),
                            (true, "Manual", "alias-manual"),
                        ]
                        .map(|(mode, title, id)| {
                            settings_button(
                                id,
                                title,
                                manual != mode,
                                a,
                                cx,
                                move |this, window, cx| {
                                    this.commit_composition();
                                    let dialog = this.settings_dialog.as_mut().unwrap();
                                    dialog.alias_manual = mode;
                                    dialog.alias_error = None;
                                    this.input.line_bounds = None;
                                    if mode {
                                        this.alias_settings_scroll.scroll_to_bottom();
                                    }
                                    this.reset_caret(cx);
                                    window.notify_text_input_changed(&this.focus_handle);
                                    cx.notify();
                                },
                            )
                            .when(manual == mode, |el| el.bg(color(c.fill_selected)))
                        }),
                    ),
                )
                .when(manual, |el| {
                    el.child(
                        div()
                            .id("alias-path")
                            .debug_selector(|| "alias-path".into())
                            .h(length(s.metric.button_height))
                            .rounded(length(s.radius.sm))
                            .border(length(s.border.hairline))
                            .border_color(color(if state.alias_error.is_some() {
                                c.diag_error
                            } else {
                                c.focus_ring
                            }))
                            .bg(color(c.surface_editor))
                            .cursor(gpui::CursorStyle::IBeam)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    let index =
                                        this.character_index_for_point(event.position, window, cx);
                                    this.commit_composition();
                                    if let Some(index) = index {
                                        let input =
                                            &mut this.settings_dialog.as_mut().unwrap().alias_path;
                                        input.select_pointer(
                                            input.buffer.utf16_offset_to_byte(index),
                                            event.modifiers.shift,
                                            event.click_count,
                                        );
                                    }
                                    this.reset_caret(cx);
                                    window.notify_text_input_changed(&this.focus_handle);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, _, window, cx| {
                                        let (focus, bounds) = owner.update(cx, |view, cx| {
                                            let dialog = view.settings_dialog.as_ref().unwrap();
                                            let bounds = paint_query(
                                                view,
                                                QueryPaint {
                                                    input: &dialog.alias_path,
                                                    placeholder: "Path relative to the project",
                                                    scroll: &dialog.alias_scroll,
                                                    target: Target::LineInput {
                                                        session: view.popup_generation,
                                                        revision: dialog.alias_path.revision,
                                                        generation: view
                                                            .input
                                                            .composition_generation,
                                                    },
                                                },
                                                bounds,
                                                window,
                                                cx,
                                            );
                                            view.input.line_bounds = Some(bounds);
                                            (view.focus_handle.clone(), bounds)
                                        });
                                        window.handle_input(
                                            &focus,
                                            ElementInputHandler::new(bounds, owner),
                                            cx,
                                        );
                                    },
                                )
                                .size_full(),
                            ),
                    )
                })
                .child(settings_button(
                    "alias-apply",
                    "Apply",
                    true,
                    a,
                    cx,
                    |this, window, cx| {
                        this.commit_composition();
                        this.apply_alias_settings(window, cx);
                    },
                ))
                .when_some(
                    state
                        .alias_error
                        .as_ref()
                        .or(state.alias_status.as_ref())
                        .cloned(),
                    |el, status| {
                        el.child(
                            div()
                                .debug_selector(|| "alias-status".into())
                                .text_color(color(if state.alias_error.is_some() {
                                    c.diag_error
                                } else {
                                    c.text_muted
                                }))
                                .child(status),
                        )
                    },
                )
            })
            .into_any_element()
    }
}

fn relative_error(root: &Path, error: &tempest_resolve::ResolveError) -> String {
    error
        .to_string()
        .replace(&format!("{}/", root.display()), "")
}
