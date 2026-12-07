use crate::{
    foundation::Foundation,
    state::{
        analysis::SYNTAX_SERVER,
        diagnostics::{Diagnostic, Severity},
        documents::{Document, DocumentId},
        syntax::statement_language,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{Context, Task};
use std::{collections::HashMap, time::Duration};

#[derive(Default)]
pub(crate) struct Host {
    documents: HashMap<DocumentId, Work>,
    lsp_epoch: u64,
}

struct Work {
    version: u64,
    language: &'static str,
    published: Vec<Diagnostic>,
    pending: Option<Task<()>>,
}

impl Foundation {
    pub(crate) fn finish_syntax_errors(
        &mut self,
        id: DocumentId,
        language: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.get_mut(id) else {
            return;
        };
        let Some(errors) = doc.syntax.take_syntax_errors() else {
            return;
        };
        let mut desired: Vec<_> = errors
            .into_iter()
            .map(|error| {
                Diagnostic::local(
                    SYNTAX_SERVER,
                    error.range,
                    Severity::Error,
                    "syntax",
                    None,
                    error.message,
                )
            })
            .collect();
        desired.sort_by_key(|row| row.range.start);
        let (published, removed) = keep_current(doc, &desired);
        if removed {
            replace(doc, &published);
            cx.notify();
        }
        if published.is_empty() && desired.is_empty() {
            self.syntax_errors.documents.remove(&id);
            return;
        }

        let version = doc.version;
        let pending = (published.len() < desired.len()).then(|| {
            let delay = cx
                .global::<ThemeAdapter>()
                .scales
                .motion
                .syntax_error_delay_ms;
            let timer = cx
                .background_executor()
                .timer(Duration::from_millis(delay as u64));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(work) = this.syntax_errors.documents.get_mut(&id) else {
                        return;
                    };
                    if work.version != version || work.language != language {
                        return;
                    }
                    work.pending = None;
                    if let Some(doc) = this.documents.get_mut(id)
                        && doc.version == version
                        && script_grammar(doc) == Some(language)
                    {
                        replace(doc, &desired);
                        work.published = desired;
                        cx.notify();
                    }
                });
            })
        });
        self.syntax_errors.documents.insert(
            id,
            Work {
                version,
                language,
                published,
                pending,
            },
        );
    }

    pub(crate) fn sync_syntax_errors(&mut self) {
        let previous = std::mem::replace(&mut self.syntax_errors.lsp_epoch, self.lsp_epoch);
        let restarted = previous != self.lsp_epoch;
        self.syntax_errors.documents.retain(|&id, work| {
            let Some(doc) = self.documents.get_mut(id) else {
                return false;
            };
            if script_grammar(doc) != Some(work.language) {
                replace(doc, &[]);
                return false;
            }
            if doc.version != work.version {
                work.pending = None;
            } else if restarted {
                // Restart clears both diagnostic stores, including held local rows.
                replace(doc, &work.published);
            }
            true
        });
    }

    pub fn syntax_errors_settled(&self) -> bool {
        self.active_syntax_ready()
            && self
                .syntax_errors
                .documents
                .values()
                .all(|work| work.pending.is_none())
    }
}

fn script_grammar(doc: &Document) -> Option<&'static str> {
    doc.mode
        .language_features_enabled()
        .then(|| statement_language(&doc.path))
        .flatten()
        .map(|language| language.id)
}

fn keep_current(doc: &mut Document, desired: &[Diagnostic]) -> (Vec<Diagnostic>, bool) {
    let current = doc
        .diagnostic_store(SYNTAX_SERVER)
        .entries
        .iter()
        .filter(|row| row.server == SYNTAX_SERVER);
    let mut remaining: Vec<_> = desired.iter().collect();
    let mut published = Vec::new();
    let mut removed = false;
    for row in current {
        if let Some(index) = remaining.iter().position(|candidate| *candidate == row) {
            remaining.swap_remove(index);
            published.push(row.clone());
        } else {
            removed = true;
        }
    }
    (published, removed)
}

fn replace(doc: &mut Document, rows: &[Diagnostic]) {
    let version = doc.version;
    let store = doc.diagnostic_store(SYNTAX_SERVER);
    if !store
        .entries
        .iter()
        .filter(|row| row.server == SYNTAX_SERVER)
        .eq(rows)
    {
        store.receive_local(SYNTAX_SERVER, rows.to_vec(), version, version);
    }
}
