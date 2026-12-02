use crate::{
    foundation::Foundation,
    state::{
        css_definitions::Index, lsp::DefinitionTarget, navigation::Request, symbols::SymbolSession,
    },
};
use futures::future::{Either, select};
use gpui::{AppContext, Context};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempest_syntax::css_index;
use tempest_text::Buffer;

pub(crate) const LOCAL_DEFINITION_GENERATION: u64 = u64::MAX;

/// A dedicated worker applies utility QoS without changing the priority of
/// pooled GPUI threads. Dropping the receiver cancels the walk and extraction.
pub(crate) fn stylesheet_worker<T: Send + 'static>(
    run: impl FnOnce(&tokio::sync::oneshot::Sender<T>) -> T + Send + 'static,
) -> io::Result<tokio::sync::oneshot::Receiver<T>> {
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("tempest-stylesheet-index".into())
        .spawn(move || {
            tempest_project::set_current_thread_utility_qos();
            if !send.is_closed() {
                let result = run(&send);
                let _ = send.send(result);
            }
        })?;
    Ok(receive)
}

pub(crate) struct StylesheetIndexInputs {
    root: PathBuf,
    dirty: HashMap<PathBuf, Buffer>,
    previous: Option<Arc<Index>>,
}

impl StylesheetIndexInputs {
    pub(crate) fn build(self, cancelled: impl Fn() -> bool) -> io::Result<Option<Arc<Index>>> {
        Index::build(&self.root, self.dirty, self.previous.as_deref(), cancelled)
            .map(|index| index.map(Arc::new))
    }
}

impl Foundation {
    /// Read the last built index for this project.
    pub fn stylesheet_index(&self) -> Option<&Index> {
        self.css_definitions
            .as_deref()
            .filter(|index| self.canonical_file_operation_root.as_deref() == Some(index.root()))
    }

    pub(crate) fn stylesheet_index_inputs(&self, root: &Path) -> StylesheetIndexInputs {
        let dirty = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                if !doc.dirty || !doc.valid_utf8 || !css_index::is_stylesheet(&doc.path) {
                    return None;
                }
                let key = doc.key()?;
                Some((
                    key.path().strip_prefix(root).ok()?.to_owned(),
                    doc.buffer.as_ref()?.snapshot(),
                ))
            })
            .collect();
        StylesheetIndexInputs {
            root: root.to_owned(),
            dirty,
            previous: self.css_definitions.clone(),
        }
    }

    pub(crate) fn local_definition_available(&self) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.valid_utf8 && doc.mode.language_features_enabled())
        else {
            return false;
        };
        let Some((key, buffer)) = doc.key().zip(doc.buffer.as_ref()) else {
            return false;
        };
        if !self
            .canonical_file_operation_root
            .as_ref()
            .is_some_and(|root| key.path().starts_with(root))
        {
            return false;
        }
        tempest_syntax::web_symbols::supports(key.path())
            || (css_index::supports_reference(key.path())
                && doc.syntax.tree(doc.version).is_some_and(|tree| {
                    css_index::jsx_class_at(tree, buffer, doc.selections.selections[0].head)
                        .is_some()
                }))
    }

    pub(crate) fn start_web_definition(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return false;
        };
        let Some(doc) = self.documents.active().filter(|doc| {
            doc.valid_utf8
                && doc.mode.language_features_enabled()
                && css_index::supports_reference(&doc.path)
        }) else {
            return false;
        };
        let Some((origin, buffer)) = doc.key().zip(doc.buffer.as_ref()) else {
            return false;
        };
        if !origin.path().starts_with(&root) {
            return false;
        }
        let origin = origin.path().to_owned();
        let byte = doc.selections.selections[0].head;
        let fallback = !tempest_syntax::web_symbols::supports(&origin);
        let server_fallback = fallback || css_index::is_stylesheet(&origin);
        let mut quick_reference = None;
        if fallback && let Some(tree) = doc.syntax.tree(doc.version) {
            quick_reference = css_index::jsx_class_at(tree, buffer, byte);
            if quick_reference.is_none() {
                return false;
            }
        }
        let buffer = buffer.snapshot();
        let inputs = self.stylesheet_index_inputs(&root);
        let incoming = match stylesheet_worker(move |send| {
            let Some(reference) = quick_reference
                .or_else(|| css_index::reference_at(&origin, &buffer.to_string(), byte))
            else {
                return Ok(None);
            };
            let index = inputs.build(|| send.is_closed())?;
            Ok(index.map(|index| {
                let targets = index.targets(&origin, &reference);
                (index, targets)
            }))
        }) {
            Ok(incoming) => incoming,
            Err(error) => {
                eprintln!("tempest-stylesheet-index: {error}");
                return false;
            }
        };
        let request = self
            .navigation
            .checkpoint(&self.documents, LOCAL_DEFINITION_GENERATION);
        self.definition_pending += 1;
        self.tooltips.hide_on_input();
        cx.spawn(async move |this, cx| {
            let outcome = match select(incoming, Box::pin(request.cancelled())).await {
                Either::Left((reply, _)) => reply.ok(),
                Either::Right((_, incoming)) => {
                    drop(incoming);
                    None
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.definition_pending -= 1;
                cx.notify();
                if !this.definition_current(&request)
                    || this.canonical_file_operation_root.as_ref() != Some(&root)
                    || this.project_switch_waiting
                {
                    return;
                }
                let targets = match outcome {
                    Some(Ok(Some((index, targets)))) => {
                        this.css_definitions = Some(index);
                        this.tailwind_unknown_index_updated(cx);
                        targets
                    }
                    Some(Err(error)) => {
                        let error: io::Error = error;
                        eprintln!("tempest-stylesheet-index: {error}");
                        Vec::new()
                    }
                    _ => Vec::new(),
                };
                match targets.len() {
                    0 if server_fallback => {
                        this.go_to_server_definition(cx);
                    }
                    0 => (),
                    1 => this.navigate_symbol_target(
                        request,
                        targets.into_iter().next().unwrap(),
                        cx,
                    ),
                    _ => this.show_stylesheet_targets(targets, request, &root, cx),
                }
            });
        })
        .detach();
        true
    }

    fn show_stylesheet_targets(
        &self,
        targets: Vec<DefinitionTarget>,
        request: Request,
        root: &Path,
        cx: &mut Context<Self>,
    ) {
        let mut symbols = Some(SymbolSession::targets(
            targets,
            request,
            &self.documents,
            root,
        ));
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        if this.focus_handle.is_focused(window)
                            && let Some(symbols) = symbols.take()
                        {
                            this.open_target_list(symbols, window, cx);
                        }
                    });
                });
            }
        });
    }
}
