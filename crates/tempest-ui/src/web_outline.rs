use crate::{
    foundation::Foundation,
    state::{
        analysis::Passive,
        documents::{Document, DocumentId},
        lsp::SymbolNode,
        outline::{Outline, OutlineData, Status},
    },
};
use gpui::{Context, Task};
use std::{collections::HashMap, ops::Range, sync::Arc, time::Duration};
use tempest_project::DocumentKey;
use tempest_syntax::web_symbols::{self, Kind};

const QUIET: Duration = Duration::from_millis(300);
const LOCAL_GENERATION: u64 = 0;

#[derive(Default)]
pub(crate) struct WebOutlines {
    entries: HashMap<DocumentId, Entry>,
}

struct Entry {
    key: DocumentKey,
    outline: Option<Outline>,
    pending: Option<(u64, Task<()>)>,
}

impl WebOutlines {
    pub(crate) fn edited(&mut self, key: &DocumentKey, old: &Range<usize>, new: &Range<usize>) {
        if let Some(outline) = self
            .entries
            .values_mut()
            .find(|entry| &entry.key == key)
            .and_then(|entry| entry.outline.as_mut())
        {
            outline.shifts.push((old.clone(), new.clone()));
        }
    }
}

fn supported(doc: &Document) -> bool {
    if crate::sfc_outline::supports(&doc.path) {
        return doc.mode.language_features_enabled() && doc.valid_utf8;
    }
    if crate::python_outline::supports(&doc.path) {
        return doc.mode.language_features_enabled() && doc.valid_utf8;
    }
    if tempest_syntax::rust_symbols::supports(&doc.path) {
        return doc.mode.language_features_enabled() && doc.valid_utf8;
    }
    doc.mode.language_features_enabled() && doc.valid_utf8 && web_symbols::supports(&doc.path)
}

impl Foundation {
    pub(crate) fn active_web_outline(&self, doc: &Document) -> Option<(Status, Option<&Outline>)> {
        if !supported(doc) {
            return None;
        }
        let outline = self
            .outline
            .web
            .entries
            .get(&doc.id)
            .filter(|entry| doc.key() == Some(&entry.key))
            .and_then(|entry| entry.outline.as_ref());
        Some((
            if outline.is_some() {
                Status::Ready
            } else {
                Status::Building
            },
            outline,
        ))
    }

    pub(crate) fn sync_web_outline(&mut self, cx: &mut Context<Self>) -> bool {
        self.outline.web.entries.retain(|&id, entry| {
            self.documents.get(id).and_then(|doc| doc.key()) == Some(&entry.key)
        });
        let Some(doc) = self.documents.active().filter(|doc| supported(doc)) else {
            return false;
        };
        let Some((key, buffer)) = doc.key().cloned().zip(doc.buffer.as_ref()) else {
            return true;
        };
        let (id, version) = (doc.id, doc.version);
        let refresh = self.analysis_allows(Passive::OutlineOnEdit, doc) || !doc.dirty;
        let entry = self.outline.web.entries.entry(id).or_insert_with(|| Entry {
            key: key.clone(),
            outline: None,
            pending: None,
        });
        if entry
            .outline
            .as_ref()
            .is_some_and(|outline| !refresh || outline.version == version)
        {
            entry.pending = None;
            return true;
        }
        if entry
            .pending
            .as_ref()
            .is_some_and(|(pending, _)| *pending == version)
        {
            return true;
        }
        let delay = entry.outline.is_some();
        let buffer = buffer.snapshot();
        let path = doc.path.clone();
        let measure = crate::web_perf::measuring_outline(&path);
        let measure_rust = crate::rust_perf::measuring(&path);
        let task = cx.spawn(async move |this, cx| {
            if delay {
                cx.background_executor().timer(QUIET).await;
            }
            let (data, rust_elapsed) = cx
                .background_executor()
                .spawn(async move {
                    let started = std::time::Instant::now();
                    let data = Arc::new(build_web_outline(&path, &buffer.to_string()));
                    if measure {
                        crate::web_perf::record_outline_build(started.elapsed());
                    }
                    (data, measure_rust.then(|| started.elapsed()))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sync_navigation_history();
                let Some(doc) = this.documents.get(id) else {
                    return;
                };
                if doc.key() != Some(&key) || doc.version != version || !supported(doc) {
                    return;
                }
                let refresh = this.analysis_allows(Passive::OutlineOnEdit, doc) || !doc.dirty;
                let Some(entry) = this.outline.web.entries.get_mut(&id) else {
                    return;
                };
                entry.pending = None;
                if refresh || entry.outline.is_none() {
                    entry.outline = Some(Outline {
                        version,
                        generation: LOCAL_GENERATION,
                        data,
                        shifts: Vec::new(),
                    });
                    if let Some(elapsed) = rust_elapsed {
                        crate::rust_perf::outline_built(elapsed);
                    }
                }
                cx.notify();
            });
        });
        entry.pending = Some((version, task));
        true
    }
}

pub(crate) fn build_web_outline(path: &std::path::Path, source: &str) -> OutlineData {
    if crate::sfc_outline::supports(path) {
        return crate::sfc_outline::build(path, source);
    }
    if crate::python_outline::supports(path) {
        return crate::python_outline::build(path, source);
    }
    if tempest_syntax::rust_symbols::supports(path) {
        let (symbols, truncated) = tempest_syntax::rust_symbols::outline(path, source);
        return outline_data(symbols, truncated);
    }
    let (symbols, truncated) = web_symbols::outline(path, source);
    outline_data(symbols, truncated)
}

pub(crate) fn outline_data(symbols: Vec<web_symbols::Symbol>, truncated: bool) -> OutlineData {
    OutlineData::new(
        symbols
            .into_iter()
            .map(|symbol| SymbolNode {
                name: symbol.name,
                detail: None,
                kind: match symbol.kind {
                    Kind::Rule | Kind::Element => 5,
                    Kind::AtRule => 3,
                    Kind::Property => 7,
                    Kind::Variable => 13,
                    Kind::Mixin | Kind::Function => 12,
                    Kind::Struct => 23,
                    Kind::Enum => 10,
                    Kind::Trait => 11,
                    Kind::Impl => 5,
                    Kind::Module => 2,
                    Kind::Constant => 14,
                    Kind::Method => 6,
                },
                deprecated: false,
                range: symbol.range,
                selection: symbol.selection,
                depth: symbol.depth,
            })
            .collect(),
        truncated,
    )
}
